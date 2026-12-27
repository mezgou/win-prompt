//! Blocking streams are confined to short-lived helpers owned by a single operation.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::domain::account::Failure;

const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const CANCELLATION_LATENCY: Duration = Duration::from_millis(40);

pub(crate) trait Transport {
    fn send(&mut self, message: Value) -> Result<(), Failure>;
    fn receive(&mut self) -> Result<Vec<u8>, Failure>;
    fn cancel(&mut self, message: Value);
}

pub(crate) struct Budget {
    pub(crate) deadline: Instant,
    pub(crate) cancelled: Arc<AtomicBool>,
}

impl Budget {
    pub(crate) fn remaining(&self) -> Result<Duration, Failure> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(Failure::Cancelled);
        }

        self.deadline
            .checked_duration_since(Instant::now())
            .ok_or(Failure::TimedOut)
    }

    pub(crate) fn wait<T>(&self, receiver: &Receiver<T>) -> Result<T, Failure> {
        loop {
            let duration = self.remaining()?.min(CANCELLATION_LATENCY);
            match receiver.recv_timeout(duration) {
                Ok(value) => {
                    self.remaining()?;
                    return Ok(value);
                }
                Err(RecvTimeoutError::Disconnected) => return Err(Failure::Transport),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

struct WriteRequest {
    line: Vec<u8>,
    acknowledgement: Option<SyncSender<Result<(), Failure>>>,
}

pub(crate) struct Pipes<'a> {
    budget: &'a Budget,
    incoming: Option<Receiver<Result<Vec<u8>, Failure>>>,
    outgoing: Option<SyncSender<WriteRequest>>,
    helpers: Vec<JoinHandle<()>>,
}

impl<'a> Pipes<'a> {
    pub(crate) fn new(budget: &'a Budget) -> Self {
        Self {
            budget,
            incoming: None,
            outgoing: None,
            helpers: Vec::with_capacity(3),
        }
    }

    /// The caller owns the process and shuts down even after partial helper startup.
    pub(crate) fn start(
        &mut self,
        mut input: impl Write + Send + 'static,
        output: impl Read + Send + 'static,
        mut errors: impl Read + Send + 'static,
    ) -> Result<(), Failure> {
        // At most one frame in each direction can be queued, for 8 MiB in total.
        let (sender, receiver) = mpsc::sync_channel(1);
        self.incoming = Some(receiver);
        self.spawn("codex-output", move || {
            let mut reader = BufReader::new(output);
            loop {
                let frame = read_frame(&mut reader);
                let failed = frame.is_err();
                if sender.send(frame).is_err() || failed {
                    return;
                }
            }
        })?;

        let (sender, receiver) = mpsc::sync_channel::<WriteRequest>(1);
        self.outgoing = Some(sender);
        self.spawn("codex-input", move || {
            for request in receiver {
                let written = input
                    .write_all(&request.line)
                    .and_then(|()| input.flush())
                    .map_err(|_| Failure::Transport);
                if let Some(ack) = request.acknowledgement {
                    let _ = ack.send(written);
                }
                if written.is_err() {
                    return;
                }
            }
        })?;

        self.spawn("codex-errors", move || {
            let _ = io::copy(&mut errors, &mut io::sink());
        })
    }

    fn spawn(&mut self, name: &str, task: impl FnOnce() + Send + 'static) -> Result<(), Failure> {
        let handle = thread::Builder::new()
            .name(name.to_owned())
            .spawn(task)
            .map_err(|_| Failure::Transport)?;
        self.helpers.push(handle);
        Ok(())
    }

    /// Disconnect queues before closing the job. A reader blocked in send must also wake.
    pub(crate) fn close(&mut self) {
        self.outgoing = None;
        self.incoming = None;
    }

    /// The job's handles and all remote pipe ends must be closed before joining.
    pub(crate) fn join(&mut self) {
        for helper in self.helpers.drain(..) {
            let _ = helper.join();
        }
    }

    fn enqueue(
        &self,
        message: Value,
        acknowledgement: Option<SyncSender<Result<(), Failure>>>,
    ) -> Result<(), Failure> {
        let mut line = serde_json::to_vec(&message).map_err(|_| Failure::Protocol)?;
        if line.len() >= MAX_FRAME_BYTES {
            return Err(Failure::Protocol);
        }
        line.push(b'\n');

        self.outgoing
            .as_ref()
            .ok_or(Failure::Transport)?
            .try_send(WriteRequest {
                line,
                acknowledgement,
            })
            .map_err(|_| Failure::Transport)
    }
}

impl Transport for Pipes<'_> {
    fn send(&mut self, message: Value) -> Result<(), Failure> {
        self.budget.remaining()?;
        let (sender, receiver) = mpsc::sync_channel(1);
        self.enqueue(message, Some(sender))?;
        self.budget.wait(&receiver)?
    }

    fn receive(&mut self) -> Result<Vec<u8>, Failure> {
        self.budget
            .wait(self.incoming.as_ref().ok_or(Failure::Transport)?)?
    }

    fn cancel(&mut self, message: Value) {
        // Best effort only. The caller still enforces a bounded exit for a stalled writer.
        let _ = self.enqueue(message, None);
    }
}

fn read_frame(reader: &mut impl BufRead) -> Result<Vec<u8>, Failure> {
    let mut line = Vec::new();
    loop {
        let block = reader.fill_buf().map_err(|_| Failure::Transport)?;
        if block.is_empty() {
            return Err(Failure::Transport);
        }

        let (chunk, complete) = match block.split_once(|&byte| byte == b'\n') {
            Some((line, _)) => (line, true),
            None => (block, false),
        };
        if chunk.len() > MAX_FRAME_BYTES - line.len() {
            return Err(Failure::Protocol);
        }

        let required = line.len() + chunk.len();
        if required > line.capacity() {
            // Reserve a power of two deliberately. Doubling a non-aligned first
            // read could otherwise grow a split frame's backing store past the cap.
            line.try_reserve_exact(required.next_power_of_two() - line.len())
                .map_err(|_| Failure::Transport)?;
        }
        line.extend_from_slice(chunk);
        let consumed = chunk.len() + usize::from(complete);
        reader.consume(consumed);
        if complete {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn splits_at_every_byte_boundary_and_accepts_crlf() {
        let first = "{\"extra\":\"é ☂\"}";
        let input = format!("{first}\r\n{{}}\n");

        for split in 1..=input.len() {
            let mut reader = BufReader::with_capacity(split, Cursor::new(input.as_bytes()));

            assert_eq!(read_frame(&mut reader).unwrap(), first.as_bytes());
            assert_eq!(read_frame(&mut reader).unwrap(), b"{}");
            assert_eq!(read_frame(&mut reader), Err(Failure::Transport));
        }
    }

    #[test]
    fn caps_before_append_and_requires_a_complete_line() {
        let mut exact = vec![b'x'; MAX_FRAME_BYTES];
        exact.push(b'\n');

        assert_eq!(read_frame(&mut &exact[..]).unwrap().len(), MAX_FRAME_BYTES);
        exact.insert(MAX_FRAME_BYTES, b'x');
        assert_eq!(read_frame(&mut &exact[..]), Err(Failure::Protocol));
        assert_eq!(read_frame(&mut &b"{}"[..]), Err(Failure::Transport));
    }
}

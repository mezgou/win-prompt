//! Only workers can block on delivery. UI commands always use try_send.

use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, TryRecvError, TrySendError};

use crate::platform::signal::Signal;

pub(super) const COMMANDS: usize = 8;
pub(super) const COMPLETIONS: usize = 32;

pub(super) struct Sender<T> {
    tx: mpsc::SyncSender<T>,
    signal: Arc<Signal>,
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            signal: Arc::clone(&self.signal),
        }
    }
}

pub(super) struct Receiver<T> {
    rx: mpsc::Receiver<T>,
    signal: Arc<Signal>,
}

pub(super) fn channel<T>(capacity: usize) -> io::Result<(Sender<T>, Receiver<T>)> {
    let (tx, rx) = mpsc::sync_channel(capacity);
    let signal = Arc::new(Signal::new()?);
    Ok((
        Sender {
            tx,
            signal: Arc::clone(&signal),
        },
        Receiver { rx, signal },
    ))
}

impl<T> Sender<T> {
    pub(super) fn wake(&self) {
        self.signal.notify();
    }

    pub(super) fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        self.tx.try_send(value)?;
        self.signal.notify();
        Ok(())
    }

    pub(super) fn complete(&self, value: T) -> bool {
        if self.tx.send(value).is_err() {
            return false;
        }
        self.signal.notify();
        true
    }
}

impl<T> Receiver<T> {
    pub(super) fn signal(&self) -> &Signal {
        &self.signal
    }

    pub(super) fn try_recv(&self) -> Result<T, TryRecvError> {
        self.rx.try_recv()
    }

    pub(super) fn recv(&self) -> Option<T> {
        self.rx.recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn backpressure_returns_the_unsent_command_to_the_ui() {
        let (sender, inbox) = channel(COMMANDS).unwrap();
        for n in 0..COMMANDS {
            sender.try_send(n).unwrap();
        }

        assert_eq!(sender.try_send(99), Err(TrySendError::Full(99)));
        assert_eq!(inbox.try_recv(), Ok(0));
        sender.try_send(99).unwrap();
        drop(sender);

        let remaining: Vec<_> = std::iter::from_fn(|| inbox.recv()).collect();
        assert_eq!(remaining, [1, 2, 3, 4, 5, 6, 7, 99]);
    }

    #[test]
    fn terminal_results_survive_a_temporarily_busy_consumer() {
        let (sender, inbox) = channel(COMPLETIONS).unwrap();
        let other = sender.clone();
        let producer = thread::spawn(move || {
            for id in 0..300 {
                assert!(sender.complete(id));
            }
        });

        for n in 0..300 {
            assert_eq!(inbox.recv(), Some(n));
        }
        producer.join().unwrap();

        drop(inbox);
        assert!(!other.complete(301));
    }
}

//! Fixed-end scans with bounded framing, decompression and resumable plain-file checkpoints.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Take};
use std::time::{Duration, Instant};

use zstd::stream::raw::{DParameter, Decoder, Operation};

use super::{Keys, normalize};
use crate::domain::usage::{Batch, Checkpoint, Digest, Gap, Issue, ScanState, Stamp};

const BLOCK: usize = 64 * 1024;
const MAX_LINE: usize = 8 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const MAX_SLICE: usize = 1024 * 1024;
pub(crate) const MAX_RECORDS: usize = 256;
pub(crate) const SLICE: Duration = Duration::from_millis(10);

/// Fingerprint bytes immediately before the last committed newline. The caller restores position.
fn boundary(file: &mut File, offset: u64, keys: &Keys) -> io::Result<Digest> {
    let mut buffer = [0; 4096];
    let length = offset.min(buffer.len() as u64);
    file.seek(SeekFrom::Start(offset - length))?;
    let bytes = &mut buffer[..length as usize];
    file.read_exact(bytes)?;

    Ok(keys.boundary(bytes))
}

fn resume(
    file: &mut File,
    stamp: Stamp,
    previous: Option<Checkpoint>,
    keys: &Keys,
) -> io::Result<Option<Checkpoint>> {
    let mut generation = 1;
    if let Some(old) = previous {
        // Replay the complete stream through deduplication. Reuse its
        // generation so repeated I/O failures cannot multiply diagnostics.
        if stamp.compressed && stamp == old.stamp && old.state == ScanState::Unreadable {
            file.rewind()?;
            return Ok(Some(Checkpoint {
                offset: 0,
                state: ScanState::Reading,
                ..old
            }));
        }

        if stamp == old.stamp
            && old.state != ScanState::Reading
            && (stamp.compressed || old.state != ScanState::Damaged)
        {
            return Ok(None);
        }

        // A same-length rewrite, truncation or changed boundary requires full replay.
        if !stamp.compressed
            && !old.stamp.compressed
            && old.state != ScanState::Damaged
            && (stamp.length > old.stamp.length || stamp == old.stamp)
            && old.offset <= old.stamp.length
            && boundary(file, old.offset, keys)? == old.boundary
        {
            return Ok(Some(Checkpoint {
                stamp,
                state: ScanState::Reading,
                ..old
            }));
        }

        generation = old
            .generation
            .checked_add(1)
            .ok_or(io::ErrorKind::InvalidData)?;
    }

    file.rewind()?;
    Ok(Some(Checkpoint {
        generation,
        stamp,
        offset: 0,
        boundary: keys.boundary(&[]),
        state: ScanState::Reading,
    }))
}

struct Archive {
    decoder: Decoder<'static>,
    source: BufReader<Take<File>>,
    finished: bool,
    budget: u64,
}

impl Archive {
    fn new(source: Take<File>) -> io::Result<Self> {
        let mut decoder = Decoder::new()?;
        decoder.set_parameter(DParameter::WindowLogMax(25))?;

        Ok(Self {
            decoder,
            source: BufReader::with_capacity(BLOCK, source),
            finished: false,
            budget: MAX_ARCHIVE,
        })
    }

    /// Drive one decoder call so even a stream of empty frames yields to control messages.
    fn read(&mut self, output: &mut [u8], encoded: &mut usize) -> Result<Option<usize>, Gap> {
        let data = self.source.fill_buf().map_err(|_| Gap::Unreadable)?;
        if data.is_empty() && self.finished {
            return if self.source.get_ref().limit() == 0 {
                Ok(None)
            } else {
                Err(Gap::Archive)
            };
        }

        let data = &data[..data.len().min(MAX_SLICE - *encoded)];
        let bytes = output.len().min(self.budget as usize + 1);
        let status = self
            .decoder
            .run_on_buffers(data, &mut output[..bytes])
            .map_err(|_| Gap::Archive)?;
        if status.bytes_read == 0 && status.bytes_written == 0 {
            return Err(Gap::Archive);
        }

        self.source.consume(status.bytes_read);
        *encoded += status.bytes_read;
        self.finished = status.remaining == 0;
        self.budget = self
            .budget
            .checked_sub(status.bytes_written as u64)
            .ok_or(Gap::Archive)?;

        Ok(Some(status.bytes_written))
    }
}

enum Input {
    Plain(Take<File>),
    Compressed(Archive),
}

impl Input {
    fn read(&mut self, output: &mut [u8], encoded: &mut usize) -> Result<Option<usize>, Gap> {
        match self {
            Self::Plain(source) => match source.read(output) {
                Ok(0) if source.limit() == 0 => Ok(None),
                Ok(0) | Err(_) => Err(Gap::Unreadable),
                Ok(n) => Ok(Some(n)),
            },
            Self::Compressed(stream) => stream.read(output, encoded),
        }
    }

    fn fingerprint(&mut self, checkpoint: &mut Checkpoint, keys: &Keys) -> io::Result<()> {
        if let Self::Plain(source) = self {
            let position = checkpoint.stamp.length - source.limit();
            checkpoint.boundary = boundary(source.get_mut(), checkpoint.offset, keys)?;
            source.get_mut().seek(SeekFrom::Start(position))?;
        }

        Ok(())
    }
}

#[derive(Default)]
struct Line {
    scratch: Vec<u8>,
    oversized: bool,
}

impl Line {
    fn receive(
        &mut self,
        bytes: &[u8],
        complete: bool,
        owner: &str,
        keys: &Keys,
        batch: &mut Batch,
    ) {
        if self.scratch.len() + bytes.len() > MAX_LINE {
            self.oversized = true;
            self.scratch = Vec::new();
        }

        if !self.oversized {
            if complete && self.scratch.is_empty() {
                normalize::observe(bytes.trim_suffix(b"\r"), owner, keys, batch);
                return;
            }

            let needed = self.scratch.len() + bytes.len();
            if needed > self.scratch.capacity() {
                let target = (2 * self.scratch.capacity()).clamp(needed, MAX_LINE);
                self.scratch.reserve_exact(target - self.scratch.len());
            }
            self.scratch.extend_from_slice(bytes);
        }

        if complete {
            if self.oversized {
                batch.issues.push(Issue::new(Gap::Oversize, None));
                self.oversized = false;
            } else {
                normalize::observe(self.scratch.trim_suffix(b"\r"), owner, keys, batch);
                if self.scratch.capacity() > BLOCK * 2 {
                    self.scratch = Vec::new();
                } else {
                    self.scratch.clear();
                }
            }
        }
    }
}

pub(crate) struct Reader {
    input: Input,
    owner: String,
    block: Box<[u8]>,
    start: usize,
    end: usize,
    line: Line,
    consumed: u64,
    checkpoint: Checkpoint,
}

impl Reader {
    /// Returns None for an unchanged settled source. The opened handle has already been checked.
    pub(crate) fn begin(
        mut file: File,
        owner: &str,
        stamp: Stamp,
        previous: Option<Checkpoint>,
        keys: &Keys,
    ) -> io::Result<Option<Self>> {
        let Some(checkpoint) = resume(&mut file, stamp, previous, keys)? else {
            return Ok(None);
        };

        let source = file.take(stamp.length - checkpoint.offset);
        let input = if stamp.compressed {
            Input::Compressed(Archive::new(source)?)
        } else {
            Input::Plain(source)
        };

        Ok(Some(Self {
            input,
            owner: owner.to_owned(),
            block: vec![0; BLOCK].into_boxed_slice(),
            start: 0,
            end: 0,
            line: Line::default(),
            consumed: checkpoint.offset,
            checkpoint,
        }))
    }

    /// A cancelled reader must be discarded. Its uncommitted checkpoint never becomes durable.
    pub(crate) fn slice(
        &mut self,
        keys: &Keys,
        max_facts: usize,
        cancelled: &impl Fn() -> bool,
    ) -> io::Result<Option<(Checkpoint, Batch)>> {
        let start = Instant::now();
        let initial = self.consumed;
        let checkpoint = self.checkpoint.offset;
        let mut encoded = 0;
        let mut records = 0;
        let mut batch = Batch::default();

        while records < MAX_RECORDS
            && self.consumed - initial < MAX_SLICE as u64
            && encoded < MAX_SLICE
            && start.elapsed() < SLICE
        {
            if cancelled() {
                return Ok(None);
            }

            if self.start == self.end {
                let left = MAX_SLICE - (self.consumed - initial) as usize;
                match self
                    .input
                    .read(&mut self.block[..BLOCK.min(left)], &mut encoded)
                {
                    Ok(Some(0)) => continue,
                    Ok(Some(size)) => {
                        self.start = 0;
                        self.end = size;
                    }
                    Ok(None) => {
                        self.checkpoint.state = if self.consumed == self.checkpoint.offset {
                            ScanState::Complete
                        } else {
                            ScanState::PendingLine
                        };
                        break;
                    }
                    Err(reason) => {
                        self.checkpoint.state =
                            if reason == Gap::Unreadable && self.checkpoint.stamp.compressed {
                                ScanState::Unreadable
                            } else {
                                ScanState::Damaged
                            };
                        batch.issues.push(Issue::new(reason, None));
                        break;
                    }
                }
            }

            let bytes = &self.block[self.start..self.end];
            let (part, lf) = match bytes.split_once(|&b| b == b'\n') {
                Some((line, _)) => (line, true),
                None => (bytes, false),
            };
            self.line.receive(part, lf, &self.owner, keys, &mut batch);
            let consumed = part.len() + usize::from(lf);
            self.start += consumed;
            self.consumed += consumed as u64;
            if lf {
                records += 1;
                self.checkpoint.offset = self.consumed;
                // Yield before decoding the next line. All facts and gaps through
                // this checkpoint must still commit together.
                if batch.facts.len() >= max_facts {
                    break;
                }
            }
        }

        if self.checkpoint.offset != checkpoint {
            self.input.fingerprint(&mut self.checkpoint, keys)?;
        }
        Ok(Some((self.checkpoint, batch)))
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    use super::*;
    use crate::history_fixture::Fixture;

    const OWNER: &str = "11111111-0000-7000-a000-123456789abc";
    const SAMPLE: &str = include_str!("../../tests/fixtures/rollout-0.180.0.jsonl");

    fn open(files: &Fixture, body: &[u8], compressed: bool) -> (Keys, Reader) {
        let path = files.0.join("fixture");
        fs::write(&path, body).unwrap();
        let keys = Keys::new([1; 32], &[2; 24], b"scope");
        let stamp = Stamp {
            length: body.len() as u64,
            modified: 8,
            compressed,
        };
        let reader = Reader::begin(File::open(&path).unwrap(), OWNER, stamp, None, &keys)
            .unwrap()
            .unwrap();

        (keys, reader)
    }

    fn drain(mut reader: Reader, keys: &Keys) -> (Checkpoint, Batch) {
        let mut result = Batch::default();
        for _ in 0..1024 {
            let (checkpoint, batch) = reader.slice(keys, MAX_RECORDS, &|| false).unwrap().unwrap();
            result.facts.extend(batch.facts);
            result.issues.extend(batch.issues);
            if checkpoint.state != ScanState::Reading {
                return (checkpoint, result);
            }
        }

        panic!("reader did not reach a terminal state")
    }

    #[test]
    fn short_and_cross_block_frames_share_the_same_normalization() {
        let files = Fixture::new();
        let record = SAMPLE.lines().next().unwrap();
        let input = " ".repeat(BLOCK - 10) + record + "\r\n" + record + "\n";
        let (keys, reader) = open(&files, input.as_bytes(), false);

        let (checkpoint, batch) = drain(reader, &keys);

        assert_eq!(checkpoint.state, ScanState::Complete);
        assert_eq!(checkpoint.offset, input.len() as u64);
        assert_eq!(batch.facts.len(), 2);
        assert!(batch.facts[0] == batch.facts[1]);
        assert!(batch.issues.is_empty());
    }

    #[test]
    fn one_reader_observes_only_its_fixed_end() {
        let files = Fixture::new();
        let (keys, reader) = open(&files, SAMPLE.as_bytes(), false);
        let mut writer = OpenOptions::new()
            .append(true)
            .open(files.0.join("fixture"))
            .unwrap();
        writer.write_all(SAMPLE.as_bytes()).unwrap();

        let (checkpoint, batch) = drain(reader, &keys);

        assert_eq!(checkpoint.offset, SAMPLE.len() as u64);
        assert_eq!(batch.facts.len(), 1);
    }

    #[test]
    fn unfinished_and_over_budget_archives_are_never_marked_complete() {
        let files = Fixture::new();
        let encoded = zstd::stream::encode_all(SAMPLE.as_bytes(), 3).unwrap();
        let mut concatenated = encoded.clone();
        concatenated.extend_from_slice(&encoded);
        let (keys, reader) = open(&files, &concatenated, true);

        let (checkpoint, batch) = drain(reader, &keys);

        assert_eq!(checkpoint.state, ScanState::Complete);
        assert_eq!(batch.facts.len(), 2);

        let (keys, mut reader) = open(&files, &encoded, true);
        let Input::Compressed(stream) = &mut reader.input else {
            panic!("expected archive");
        };
        stream.budget = (SAMPLE.len() - 1) as u64;

        let (checkpoint, batch) = drain(reader, &keys);
        assert_eq!(checkpoint.state, ScanState::Damaged);
        assert_eq!(batch.issues[0].reason, Gap::Archive);

        let (keys, reader) = open(&files, &encoded[..encoded.len() - 1], true);
        let (checkpoint, _) = drain(reader, &keys);
        assert_eq!(checkpoint.state, ScanState::Damaged);
    }

    #[test]
    fn decoder_rejects_an_oversize_window_before_allocating_it() {
        let files = Fixture::new();
        let mut encoder = zstd::stream::Encoder::new(Vec::new(), 1).unwrap();
        encoder.window_log(26).unwrap();
        encoder.include_contentsize(false).unwrap();
        encoder.write_all(SAMPLE.as_bytes()).unwrap();
        let encoded = encoder.finish().unwrap();
        let (keys, reader) = open(&files, &encoded, true);

        let (checkpoint, batch) = drain(reader, &keys);

        assert_eq!(checkpoint.state, ScanState::Damaged);
        assert_eq!(batch.issues[0].reason, Gap::Archive);
    }

    #[test]
    fn no_cursor_can_advance_past_a_fragment() {
        let files = Fixture::new();
        let input = SAMPLE.to_owned() + &"x".repeat(MAX_SLICE * 2);
        let (keys, mut reader) = open(&files, input.as_bytes(), false);

        let (checkpoint, _) = reader
            .slice(&keys, MAX_RECORDS, &|| false)
            .unwrap()
            .unwrap();

        assert_eq!(checkpoint.state, ScanState::Reading);
        assert!(reader.consumed <= MAX_SLICE as u64);
        assert!(checkpoint.offset <= SAMPLE.len() as u64);
        let (last, _) = drain(reader, &keys);
        assert_eq!(last.offset, SAMPLE.len() as u64);
        assert_eq!(last.state, ScanState::PendingLine);
    }
}

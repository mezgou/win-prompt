//! Canonical rust-v0.180.0 rollout names and a depth-first, resumable inventory.

use std::fs::ReadDir;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use jiff::civil::{Date, DateTime};

use crate::domain::usage::Gap;

const DIRECTORIES: [&str; 2] = ["sessions", "archived_sessions"];

pub(super) fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, ch)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                ch == b'-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
}

/// The first ID identifies the owning thread, including after a revert.
pub(crate) fn owner(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?.trim_suffix(".zst");
    let core = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    let mut time: [u8; 19] = core.as_bytes().get(..19)?.try_into().ok()?;
    if time[10] != b'T' || time[13] != b'-' || time[16] != b'-' || time[17] > b'5' {
        return None;
    }

    time[13] = b':';
    time[16] = b':';
    str::from_utf8(&time).ok()?.parse::<DateTime>().ok()?;

    let ids = core.get(19..)?.strip_prefix('-')?;
    let (thread, rollout) = ids.split_once('_').unwrap_or((ids, ids));

    (uuid(thread) && uuid(rollout)).then_some(thread)
}

pub(crate) enum Visit {
    Candidate(PathBuf, u64),
    Continue,
    Gap(Gap),
    Done,
}

pub(crate) struct Inventory {
    home: PathBuf,
    next_root: usize,
    recent: PathBuf,
    visited_recent: bool,
    stack: Vec<ReadDir>,
    readable: bool,
}

impl Inventory {
    pub(crate) fn new(home: &Path, date: Date) -> Self {
        let recent = home
            .join("sessions")
            .join(format!("{:04}", date.year()))
            .join(format!("{:02}", date.month()))
            .join(format!("{:02}", date.day()));

        Self {
            home: home.to_owned(),
            recent,
            visited_recent: false,
            next_root: 0,
            stack: Vec::new(),
            readable: false,
        }
    }

    /// Take at most one directory entry. The runtime validates each directory before traversal.
    pub(crate) fn step(&mut self, mut open: impl FnMut(&Path) -> io::Result<ReadDir>) -> Visit {
        let Some(entries) = self.stack.last_mut() else {
            if self.next_root == 0 {
                self.next_root = 1;
                // This path is only a priority hint. The full walk still includes every year.
                if let Ok(entries) = open(&self.recent) {
                    self.visited_recent = true;
                    self.stack.push(entries);
                }
                return Visit::Continue;
            }
            let Some(name) = DIRECTORIES.get(self.next_root - 1) else {
                if !self.readable {
                    self.readable = true;
                    return Visit::Gap(Gap::Missing);
                }

                return Visit::Done;
            };

            self.next_root += 1;
            return match open(&self.home.join(name)) {
                Ok(entries) => {
                    self.readable = true;
                    self.stack.push(entries);
                    Visit::Continue
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => Visit::Continue,
                Err(_) => Visit::Gap(Gap::Unreadable),
            };
        };

        let Some(entry) = entries.next() else {
            self.stack.pop();
            return Visit::Continue;
        };
        let Ok(entry) = entry else {
            return Visit::Gap(Gap::Unreadable);
        };
        let Ok(metadata) = entry.metadata() else {
            return Visit::Gap(Gap::Unreadable);
        };

        if metadata.is_dir() {
            if self.visited_recent && entry.path() == self.recent {
                return Visit::Continue;
            }
            if self.stack.len() >= 32 {
                return Visit::Gap(Gap::Unreadable);
            }

            match open(&entry.path()) {
                Ok(entries) => self.stack.push(entries),
                Err(_) => return Visit::Gap(Gap::Unreadable),
            }
        } else if owner(&entry.path()).is_some() {
            return Visit::Candidate(entry.path(), metadata.last_write_time());
        } else if metadata.file_type().is_symlink() {
            return Visit::Gap(Gap::Unreadable);
        }

        Visit::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_owner_survives_an_independent_rollout_id() {
        let id = "01020304-0000-7000-a000-123456789abc";
        let stamp = "rollout-2026-02-28T15-26-03-";
        for suffix in [
            ".jsonl",
            ".jsonl.zst",
            "_11111111-0000-7000-a000-123456789abc.jsonl",
        ] {
            let name = format!("{stamp}{id}{suffix}");
            assert_eq!(owner(Path::new(&name)), Some(id));
        }

        for suffix in [
            ".json",
            ".jsonl.backup",
            ".jsonl.zst.zst",
            "_bad.jsonl",
            ".JSONL",
        ] {
            assert_eq!(owner(Path::new(&format!("{stamp}{id}{suffix}"))), None);
        }
        let invalid = format!("rollout-2026-02-29T15-26-03-{id}.jsonl");
        assert_eq!(owner(Path::new(&invalid)), None);
        let leap_second = format!("rollout-2026-12-27T15-26-60-{id}.jsonl");
        assert_eq!(owner(Path::new(&leap_second)), None);
        assert_eq!(owner(Path::new("rollout-.jsonl")), None);
    }
}

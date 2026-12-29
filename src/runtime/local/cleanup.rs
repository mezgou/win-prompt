//! Recover private index files independently of source access and saved history consent.

use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;

use super::{ClockHold, HistoryError};
use crate::domain::usage::RETENTION_MS;
use crate::platform::local::{Directory, IndexFiles, IndexStamp};
use crate::storage::index::{check_version, check_wal};

/// Inspect the pinned files before SQLite can recover or checkpoint them. A
/// separate quarantine does not prevent use of a compatible live database.
pub(crate) fn database_for_open(files: IndexFiles) -> Result<PathBuf, HistoryError> {
    let path = files.database_path();
    check_versions(&files, path.as_deref())?;

    path.ok_or(HistoryError::RebuildRequired)
}

/// Probe only WinPrompt's fixed set of private files. Never read a Codex home or decrypt a key.
pub(crate) fn inspect_index(directory: &Directory) -> Result<bool, HistoryError> {
    Ok(!checked_index_files(directory)?.is_empty())
}

/// Call only after explicit approval and durable revocation, with the scan closed.
/// Repeat the version check even if a previous inspection found a removable index.
pub(crate) fn clear_index(directory: &Directory) -> Result<(), HistoryError> {
    checked_index_files(directory)?
        .remove()
        .map_err(|_| HistoryError::Unavailable)
}

fn checked_index_files(directory: &Directory) -> Result<IndexFiles, HistoryError> {
    let files = directory
        .index_files()
        .map_err(|_| HistoryError::Unavailable)?;
    check_versions(&files, None)?;

    Ok(files)
}

fn check_versions(files: &IndexFiles, active: Option<&Path>) -> Result<(), HistoryError> {
    for (path, file) in files.databases() {
        if active.is_none_or(|selected| selected == path) {
            check_version(&path, file)?;
        }
    }
    if let Some(wal) = files.wal() {
        check_wal(wal)?;
    }

    Ok(())
}

#[derive(Default)]
pub(crate) struct Quarantine {
    pending: Option<Expiry>,
}

struct Expiry {
    archive: IndexStamp,
    deadline_ms: i64,
    hold: Option<ClockHold>,
}

impl Quarantine {
    /// Schedule the age limit of a closed quarantine. Recheck wall and monotonic
    /// clocks before expiring it. An error disarms the timer until the next check.
    /// Returns true only after removing a quarantine, never for a missing file.
    pub(crate) fn check(
        &mut self,
        directory: &Directory,
        now: Timestamp,
    ) -> Result<bool, HistoryError> {
        let previous = self.pending.take();
        let files = directory
            .quarantine_files()
            .map_err(|_| HistoryError::Unavailable)?;
        let Some(archive) = files.archive() else {
            return Ok(false);
        };

        let previous = previous.filter(|old| old.archive == archive);
        if previous.is_none() {
            check_versions(&files, None)?;
        }

        let wall = now.as_millisecond();
        let modified = Timestamp::try_from(archive.modified)
            .map_err(|_| HistoryError::Unavailable)?
            .as_millisecond();
        let deadline_ms = modified.saturating_add(RETENTION_MS);
        let hold = if wall < deadline_ms {
            None
        } else {
            let Some(hold) = ClockHold::observe(previous.and_then(|old| old.hold), modified, wall)
            else {
                check_versions(&files, None)?;
                files.remove().map_err(|_| HistoryError::Unavailable)?;
                return Ok(true);
            };
            Some(hold)
        };

        self.pending = Some(Expiry {
            archive,
            deadline_ms,
            hold,
        });
        Ok(false)
    }

    /// The local worker can wait indefinitely when no quarantine exists.
    pub(crate) fn delay(&self, now: Timestamp) -> Option<Duration> {
        let expiry = self.pending.as_ref()?;
        if let Some(hold) = &expiry.hold {
            return Some(hold.delay());
        }

        let remaining = expiry.deadline_ms.saturating_sub(now.as_millisecond());
        Some(Duration::from_millis(remaining.max(0) as u64))
    }
}

#[cfg(test)]
mod tests;

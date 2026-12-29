//! Single-owner SQLite index. Never convert SQL errors into user-visible strings.

mod prune;
mod query;
mod version;
mod write;

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::{Connection, Error, ErrorCode, OpenFlags, OptionalExtension, Transaction, params};

use crate::domain::usage::{Checkpoint, Digest, HistoryError, ScanState, Stamp};

pub(crate) use query::Cursor;
pub(crate) use version::{check_version, check_wal};
pub(crate) use write::Update;

const SCHEMA: i64 = 1;
const DECODER: i64 = 3;
const DAY_MS: i64 = 86_400_000;
const PAGE: usize = 256;

impl From<Error> for HistoryError {
    fn from(error: Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => Self::DiskFull,
            Some(
                ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase | ErrorCode::SchemaChanged,
            ) => Self::RebuildRequired,
            _ => match error {
                Error::FromSqlConversionFailure(..)
                | Error::IntegralValueOutOfRange(..)
                | Error::InvalidColumnType(..)
                | Error::SqlInputError { .. }
                | Error::QueryReturnedNoRows
                | Error::InvalidQuery => Self::RebuildRequired,
                _ => Self::Unavailable,
            },
        }
    }
}

pub(crate) struct Index {
    db: Connection,
    scope: Digest,
    touches: Vec<Digest>,
    pub(crate) last_observed: Option<i64>,
}

impl Index {
    /// Caller supplies a trusted, private database path and the identifier for this index key.
    pub(crate) fn open(path: &Path, scope: Digest) -> Result<Self, HistoryError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let mut db = connect(path, flags)?;
        db.busy_timeout(Duration::ZERO)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        db.execute_batch(
            "PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = ON;
            PRAGMA temp_store = MEMORY; PRAGMA secure_delete = ON;",
        )?;

        let version = version::user_version(&db)?;
        match version {
            SCHEMA => {
                // Refuse unknown metadata before changing any persistent journal setting.
                validate_meta(&db, &scope)?;
            }
            0 => {
                let occupied: bool =
                    db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema)", [], |row| {
                        row.get(0)
                    })?;
                if occupied {
                    version::check_metadata(&db)?;
                    return Err(HistoryError::RebuildRequired);
                }

                // Smaller pages limit journal traffic from random response keys.
                // Keep the existing page size on every previously created index.
                db.execute_batch("PRAGMA page_size = 2048")?;
            }
            n if n > SCHEMA => return Err(HistoryError::NewerIndex),
            _ => return Err(HistoryError::RebuildRequired),
        }

        let journal: String = db.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
        if journal != "delete" {
            return Err(HistoryError::Unavailable);
        }
        db.execute_batch("PRAGMA cache_size = -1024; PRAGMA synchronous = FULL")?;

        if version == 0 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("migrations/001_usage.sql"))?;
            tx.execute(
                "INSERT INTO meta(id,scope,format,decoder) VALUES(1,?1,?2,?3)",
                params![scope, SCHEMA, DECODER],
            )?;
            tx.commit()?;
        }

        // The first import can be interrupted before its inventory completes.
        // Its committed cursors still carry the last observed retention clock.
        let tx = db.transaction()?;
        let last_observed = match validate_meta(&tx, &scope)? {
            Some(at) => Some(at),
            None => tx.query_row("SELECT max(seen) FROM source", [], |row| row.get(0))?,
        };
        tx.commit()?;

        Ok(Self {
            db,
            scope,
            touches: Vec::new(),
            last_observed,
        })
    }

    pub(crate) fn checkpoint(
        &mut self,
        key: Digest,
        now_ms: i64,
    ) -> Result<Option<Checkpoint>, HistoryError> {
        let tx = self.db.transaction()?;
        validate_meta(&tx, &self.scope)?;
        let stored = lookup(&tx, key)?;
        tx.commit()?;

        let Some((checkpoint, seen)) = stored else {
            return Ok(None);
        };

        // One persisted observation per day is sufficient to distinguish absent sources.
        if seen < now_ms.saturating_sub(DAY_MS) {
            self.touches.push(key);
            if self.touches.len() >= PAGE {
                self.flush_seen(now_ms)?;
            }
        }

        Ok(Some(checkpoint))
    }

    fn flush_seen(&mut self, now_ms: i64) -> Result<(), HistoryError> {
        if self.touches.is_empty() {
            return Ok(());
        }

        let tx = self.db.transaction()?;
        validate_meta(&tx, &self.scope)?;
        {
            let mut statement = tx.prepare_cached("UPDATE source SET seen=?1 WHERE key=?2")?;
            for key in &self.touches {
                statement.execute(params![now_ms, key])?;
            }
        }
        tx.commit()?;
        self.touches.clear();

        Ok(())
    }

    pub(crate) fn reconciled(&mut self, now_ms: i64) -> Result<(), HistoryError> {
        self.flush_seen(now_ms)?;
        let tx = self.db.transaction()?;
        validate_meta(&tx, &self.scope)?;
        tx.execute("UPDATE meta SET reconciled=?1 WHERE id=1", [now_ms])?;
        tx.commit()?;
        self.last_observed = Some(now_ms);

        Ok(())
    }
}

/// Keep the synchronous flush visible to the worker's batch estimate.
fn timed_commit(tx: Transaction<'_>) -> Result<Duration, HistoryError> {
    let start = Instant::now();
    tx.commit()?;
    Ok(start.elapsed())
}

fn connect(path: &Path, flags: OpenFlags) -> rusqlite::Result<Connection> {
    // The default Windows VFS has a MAX_PATH-sized buffer. Use SQLite's
    // locking long-path VFS for deep profile paths and their encoded URIs.
    if path.as_os_str().len() >= 260 {
        Connection::open_with_flags_and_vfs(path, flags, c"win32-longpath")
    } else {
        Connection::open_with_flags(path, flags)
    }
}

/// Validate ownership in the same SQLite snapshot as the facts or mutation it protects.
fn validate_meta(db: &Connection, scope: &Digest) -> Result<Option<i64>, HistoryError> {
    let result = read_meta(db, scope);
    if result == Err(HistoryError::RebuildRequired) {
        // An unfamiliar or partially damaged table can still identify a newer revision.
        version::check_metadata(db)?;
    }

    result
}

fn read_meta(db: &Connection, scope: &Digest) -> Result<Option<i64>, HistoryError> {
    let version = version::user_version(db)?;
    if version > SCHEMA {
        return Err(HistoryError::NewerIndex);
    }

    // Test the singleton invariant in the same bounded read as the versions.
    // Filtering by id would hide a second row with a different key.
    let mut statement =
        db.prepare_cached("SELECT id,scope,format,decoder,reconciled FROM main.meta LIMIT 2")?;
    let mut rows = statement.query([])?;
    let row = rows.next()?.ok_or(HistoryError::RebuildRequired)?;
    let id: i64 = row.get(0)?;
    let stored: Digest = row.get(1)?;
    let format: i64 = row.get(2)?;
    let decoder: i64 = row.get(3)?;
    let reconciled = row.get(4)?;

    if format > SCHEMA || decoder > DECODER {
        return Err(HistoryError::NewerIndex);
    }
    if version != SCHEMA || format != SCHEMA || decoder != DECODER || scope != &stored {
        return Err(HistoryError::RebuildRequired);
    }
    if id != 1 || rows.next()?.is_some() {
        return Err(HistoryError::RebuildRequired);
    }

    Ok(reconciled)
}

fn lookup(db: &Connection, key: Digest) -> Result<Option<(Checkpoint, i64)>, HistoryError> {
    let mut statement = db.prepare_cached(
        "SELECT generation,archive,byte_length,modified,committed,boundary,state,seen
         FROM source WHERE key=?1",
    )?;
    let mut result = statement
        .query_row([key], |r| {
            let state = match r.get_ref(6)?.as_str()? {
                "reading" => ScanState::Reading,
                "complete" => ScanState::Complete,
                "pending" => ScanState::PendingLine,
                "damaged" => ScanState::Damaged,
                _ => return Err(Error::InvalidQuery),
            };

            let checkpoint = Checkpoint {
                generation: r.get(0)?,
                stamp: Stamp {
                    compressed: r.get(1)?,
                    length: r.get(2)?,
                    modified: r.get(3)?,
                },
                offset: r.get(4)?,
                boundary: r.get(5)?,
                state,
            };

            Ok((checkpoint, r.get(7)?))
        })
        .optional()?;

    // Older indexes also store both kinds of archive failure as "damaged".
    // Only the current generation can request a retry. A decoder error
    // takes precedence if it followed a temporary failure during replay.
    if let Some((checkpoint, _)) = &mut result
        && checkpoint.stamp.compressed
        && checkpoint.state == ScanState::Damaged
    {
        let unreadable: bool = db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM gap WHERE source_key=?1 AND generation=?2
                 AND reason='unreadable' AND at_ms=-1 AND related=x'')
                 AND NOT EXISTS(SELECT 1 FROM gap WHERE source_key=?1 AND generation=?2
                 AND reason='archive')",
            )?
            .query_row(params![key, checkpoint.generation], |row| row.get(0))?;
        if unreadable {
            checkpoint.state = ScanState::Unreadable;
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests;

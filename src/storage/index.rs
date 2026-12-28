//! Single-owner SQLite index. Never convert SQL errors into user-visible strings.

mod query;
mod write;

use std::path::Path;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, Error, ErrorCode, OpenFlags, OptionalExtension, params};

use crate::domain::usage::{Checkpoint, Digest, HistoryError, ScanState, Stamp};

pub(crate) use query::Cursor;
pub(crate) use write::Update;

const SCHEMA: i64 = 1;
const DECODER: i64 = 2;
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
    pub(crate) last_reconciled: Option<i64>,
}

impl Index {
    /// Caller supplies a trusted, private database path and the identifier for this index key.
    pub(crate) fn open(path: &Path, scope: Digest) -> Result<Self, HistoryError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let mut db = Connection::open_with_flags(path, flags)?;
        db.busy_timeout(Duration::ZERO)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        db.execute_batch(
            "PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = ON;
            PRAGMA temp_store = MEMORY; PRAGMA secure_delete = ON;",
        )?;

        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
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

        let last_reconciled = validate_meta(&db, &scope)?;
        Ok(Self {
            db,
            scope,
            touches: Vec::new(),
            last_reconciled,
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
        self.last_reconciled = Some(now_ms);

        Ok(())
    }

    /// Dated evidence expires even if part of the current inventory cannot be read.
    pub(crate) fn prune(&mut self, before_ms: i64, complete: bool) -> Result<bool, HistoryError> {
        let tx = self.db.transaction()?;
        validate_meta(&tx, &self.scope)?;
        let facts = tx.execute(
            "DELETE FROM fact WHERE response IN
             (SELECT response FROM fact WHERE at_ms < ?1 LIMIT ?2)",
            params![before_ms, PAGE],
        )?;
        let gaps = tx.execute(
            "DELETE FROM gap WHERE rowid IN
             (SELECT rowid FROM gap WHERE at_ms >= 0 AND at_ms < ?1 LIMIT ?2)",
            params![before_ms, PAGE],
        )?;
        let days = tx.execute(
            "DELETE FROM source_day WHERE (source_key,generation,day_ms) IN
             (SELECT source_key,generation,day_ms FROM source_day WHERE day_ms < ?1 LIMIT ?2)",
            params![before_ms.saturating_sub(before_ms.rem_euclid(DAY_MS)), PAGE],
        )?;
        let sources = if complete {
            tx.execute(
                "DELETE FROM source WHERE key IN
                 (SELECT key FROM source WHERE seen < ?1 LIMIT ?2)",
                params![before_ms, PAGE],
            )?
        } else {
            0
        };
        tx.commit()?;

        Ok([facts, gaps, days, sources].contains(&PAGE))
    }
}

/// Validate ownership in the same SQLite snapshot as the facts or mutation it protects.
fn validate_meta(db: &Connection, scope: &Digest) -> Result<Option<i64>, HistoryError> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let (stored, format, decoder, reconciled): (Digest, i64, i64, Option<i64>) = db
        .prepare_cached("SELECT scope,format,decoder,reconciled FROM meta WHERE id=1")?
        .query_row([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
    if version > SCHEMA || format > SCHEMA || decoder > DECODER {
        return Err(HistoryError::NewerIndex);
    }
    if version != SCHEMA || format != SCHEMA || decoder != DECODER || scope != &stored {
        return Err(HistoryError::RebuildRequired);
    }

    Ok(reconciled)
}

fn lookup(db: &Connection, key: Digest) -> Result<Option<(Checkpoint, i64)>, HistoryError> {
    let mut statement = db.prepare_cached(
        "SELECT generation,archive,byte_length,modified,committed,boundary,state,seen
         FROM source WHERE key=?1",
    )?;
    let result = statement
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

    Ok(result)
}

#[cfg(test)]
mod tests;

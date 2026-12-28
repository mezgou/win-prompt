//! Inspect the version of a closed index without recovering it or reading usage rows.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};
use url::Url;

use super::{DECODER, SCHEMA, connect};
use crate::domain::usage::HistoryError;

/// The caller pins a checked, private file for the duration of this read.
/// A damaged index can be discarded. A newer index must remain untouched.
pub(crate) fn check_version(path: &Path, file: &File) -> Result<(), HistoryError> {
    let Some(header) = prefix::<64>(file)? else {
        return Ok(());
    };
    if !header.starts_with(b"SQLite format 3\0") {
        return Ok(());
    }

    // The user version may survive a damaged schema or a truncated first page.
    let version = u32::from_be_bytes([header[60], header[61], header[62], header[63]]);
    if i64::from(version) > SCHEMA {
        return Err(HistoryError::NewerIndex);
    }

    match metadata(path) {
        Ok(()) | Err(HistoryError::RebuildRequired) => Ok(()),
        Err(error) => Err(error),
    }
}

/// WinPrompt uses a DELETE journal. A nonempty WAL may contain a committed
/// revision that an immutable reader of the main file cannot see.
pub(crate) fn check_wal(file: &File) -> Result<(), HistoryError> {
    if let Some(header) = prefix::<33>(file)?
        && matches!(header[..4], [0x37, 0x7f, 0x06, 0x82 | 0x83])
    {
        return Err(HistoryError::Unavailable);
    }

    Ok(())
}

fn prefix<const N: usize>(mut file: &File) -> Result<Option<[u8; N]>, HistoryError> {
    let length = file
        .metadata()
        .map_err(|_| HistoryError::Unavailable)?
        .len();
    if length < N as u64 {
        return Ok(None);
    }

    let mut header = [0; N];
    file.rewind()
        .and_then(|_| file.read_exact(&mut header))
        .map_err(|_| HistoryError::Unavailable)?;

    Ok(Some(header))
}

fn metadata(path: &Path) -> Result<(), HistoryError> {
    // The checked file cannot change. Do not recover a journal, create sidecars
    // or interpret a literal '%' or '#' in the profile as a URI component.
    let mut uri = Url::from_file_path(path).map_err(|_| HistoryError::Unavailable)?;
    uri.set_query(Some("immutable=1"));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = connect(Path::new(uri.as_str()), flags)?;
    db.busy_timeout(Duration::ZERO)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    db.execute_batch(
        "PRAGMA trusted_schema = OFF; PRAGMA query_only = ON; PRAGMA temp_store = MEMORY;",
    )?;

    check_metadata(&db)
}

pub(super) fn check_metadata(db: &Connection) -> Result<(), HistoryError> {
    let table: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema
         WHERE name='meta' COLLATE NOCASE AND type='table' AND rootpage>0)",
        [],
        |row| row.get(0),
    )?;
    if !table {
        return Ok(());
    }

    // Read each revision independently. A missing column must not hide a
    // newer sibling, even if the scope column or singleton key is gone.
    for (sql, maximum) in [
        ("SELECT format>?1 FROM main.meta LIMIT 1", SCHEMA),
        ("SELECT decoder>?1 FROM main.meta LIMIT 1", DECODER),
    ] {
        let result = db
            .query_row(sql, [maximum], |row| row.get::<_, bool>(0))
            .map_err(HistoryError::from);
        match result {
            Ok(true) => return Err(HistoryError::NewerIndex),
            Ok(false) | Err(HistoryError::RebuildRequired) => {}
            Err(error) => return Err(error),
        }
    }

    Ok(())
}

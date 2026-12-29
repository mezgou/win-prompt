use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use rusqlite::Connection;

use super::*;
use crate::history_fixture::Fixture;
use crate::platform::local::Instance;
use crate::storage::index::Index;

const KEY: &str = "index.key";
const DATABASE: &str = "usage.sqlite3";
const ARCHIVE: &str = "usage.sqlite3.invalid";
const JOURNAL: &str = "usage.sqlite3-journal";
const WAL: &str = "usage.sqlite3-wal";
const SHM: &str = "usage.sqlite3-shm";
const WRITTEN: i64 = 1_798_330_000_000;
const LIMIT: i64 = WRITTEN + RETENTION_MS;

fn private(fixture: &Fixture) -> (Directory, PathBuf) {
    // The test fixture uses a canonical path. The app directory requires DOS syntax.
    let path = std::env::temp_dir()
        .join(fixture.0.file_name().unwrap())
        .join("private %23 # Δ");
    let directory = Instance::at(&path).unwrap().unwrap().directory();

    (directory, path)
}

fn stamp(path: &Path) {
    let modified = UNIX_EPOCH + Duration::from_millis(WRITTEN as u64);
    let file = OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(modified).unwrap();
}

fn wall(at: i64) -> Timestamp {
    Timestamp::from_millisecond(at).unwrap()
}

fn advance(state: &mut Quarantine) {
    let pending = state.pending.as_mut().unwrap();
    pending.hold.as_mut().unwrap().since = Instant::now() - Duration::from_secs(10);
}

#[test]
fn discovery_never_mints_a_key_or_requires_source_access() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let mut quarantine = Quarantine::default();

    assert!(!inspect_index(&directory).unwrap());
    assert!(!quarantine.check(&directory, wall(LIMIT)).unwrap());
    assert_eq!(quarantine.delay(wall(LIMIT)), None);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    assert!(directory.read_settings().unwrap().is_none());

    directory.write_settings(b"{invalid").unwrap();
    let other = root.join("usage.sqlite3.extra");
    fs::write(&other, b"preserve").unwrap();
    for name in [KEY, DATABASE, ARCHIVE, JOURNAL, SHM, WAL] {
        let path = root.join(name);
        fs::write(&path, b"synthetic unreadable data").unwrap();

        assert!(inspect_index(&directory).unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"synthetic unreadable data");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
        clear_index(&directory).unwrap();
        clear_index(&directory).unwrap();

        assert!(!inspect_index(&directory).unwrap());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
        assert_eq!(fs::read(&other).unwrap(), b"preserve");
        assert_eq!(directory.read_settings().unwrap().unwrap(), b"{invalid");
    }
}

#[test]
fn a_newer_file_blocks_explicit_removal_and_quarantine_expiry() {
    for name in [DATABASE, ARCHIVE] {
        for sql in [
            "PRAGMA user_version=9",
            "UPDATE meta SET format=9",
            "UPDATE meta SET decoder=9",
        ] {
            let fixture = Fixture::new();
            let (directory, root) = private(&fixture);
            let path = root.join(name);
            let key = directory.index_key().unwrap();
            drop(Index::open(&path, [1; 32]).unwrap());
            assert!(inspect_index(&directory).unwrap());
            Connection::open(&path).unwrap().execute_batch(sql).unwrap();
            stamp(&path);
            let original = fs::read(&path).unwrap();

            assert_eq!(inspect_index(&directory), Err(HistoryError::NewerIndex));
            assert_eq!(clear_index(&directory), Err(HistoryError::NewerIndex));
            if name == ARCHIVE {
                let mut quarantine = Quarantine::default();
                assert_eq!(
                    quarantine.check(&directory, wall(LIMIT)),
                    Err(HistoryError::NewerIndex)
                );
                assert_eq!(quarantine.delay(wall(LIMIT)), None);
            }

            assert_eq!(fs::read(path).unwrap(), original);
            assert!(directory.index_key().unwrap() == key);
            assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
        }
    }
}

#[test]
fn a_damaged_newer_header_and_an_uncheckpointed_wal_are_preserved() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let database = root.join(DATABASE);
    let mut header = [0; 64];
    header[..16].copy_from_slice(b"SQLite format 3\0");
    header[60..].copy_from_slice(&12_u32.to_be_bytes());
    fs::write(&database, header).unwrap();

    assert_eq!(inspect_index(&directory), Err(HistoryError::NewerIndex));
    assert_eq!(clear_index(&directory), Err(HistoryError::NewerIndex));
    assert_eq!(fs::read(&database).unwrap(), header);

    fs::remove_file(&database).unwrap();
    drop(Index::open(&database, [1; 32]).unwrap());
    let original = fs::read(&database).unwrap();

    // Removal must recheck the files even if the last inspection preceded the WAL.
    assert!(inspect_index(&directory).unwrap());
    let mut wal = [0; 64];
    wal[..4].copy_from_slice(&0x377f_0682_u32.to_be_bytes());
    fs::write(root.join(WAL), wal).unwrap();

    assert_eq!(clear_index(&directory), Err(HistoryError::Unavailable));
    assert_eq!(fs::read(&database).unwrap(), original);
    assert_eq!(fs::read(root.join(WAL)).unwrap(), wal);
    assert!(!root.join(SHM).exists());

    // A surviving WAL can be the only remaining copy of a committed revision.
    fs::remove_file(&database).unwrap();
    let files = directory.index_files().unwrap();
    assert_eq!(database_for_open(files), Err(HistoryError::Unavailable));
    assert_eq!(inspect_index(&directory), Err(HistoryError::Unavailable));
    assert_eq!(clear_index(&directory), Err(HistoryError::Unavailable));
    assert_eq!(fs::read(root.join(WAL)).unwrap(), wal);
    assert!(!database.exists());
    assert!(!root.join(KEY).exists());
}

#[test]
fn inspection_and_cleanup_reject_unsafe_entries_or_a_busy_database() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let key = directory.index_key().unwrap();
    let database = root.join(DATABASE);
    drop(Index::open(&database, [1; 32]).unwrap());
    let original = fs::read(&database).unwrap();
    let other = root.join("unrelated");
    fs::write(&other, b"keep").unwrap();
    fs::hard_link(&other, root.join(ARCHIVE)).unwrap();

    assert_eq!(inspect_index(&directory), Err(HistoryError::Unavailable));
    assert_eq!(clear_index(&directory), Err(HistoryError::Unavailable));
    fs::remove_file(root.join(ARCHIVE)).unwrap();

    let busy = File::open(&database).unwrap();
    assert_eq!(clear_index(&directory), Err(HistoryError::Unavailable));
    drop(busy);

    assert_eq!(fs::read(&database).unwrap(), original);
    assert_eq!(fs::read(&other).unwrap(), b"keep");
    assert!(directory.index_key().unwrap() == key);
    clear_index(&directory).unwrap();
    assert!(!inspect_index(&directory).unwrap());
    assert_eq!(fs::read(other).unwrap(), b"keep");
}

#[test]
fn expiry_is_one_shot_after_the_clock_has_been_revalidated() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    directory.write_settings(b"preserve").unwrap();
    let _key = directory.index_key().unwrap();
    fs::write(root.join(DATABASE), b"corrupt").unwrap();
    stamp(&root.join(DATABASE));
    directory.quarantine_index().unwrap();
    for name in [JOURNAL, WAL, SHM] {
        fs::write(root.join(name), b"stale").unwrap();
    }

    let mut quarantine = Quarantine::default();
    let early = wall(LIMIT - 1);
    assert!(!quarantine.check(&directory, early).unwrap());
    assert_eq!(quarantine.delay(early), Some(Duration::from_millis(1)));
    assert_eq!(quarantine.delay(wall(LIMIT)), Some(Duration::ZERO));
    assert!(!quarantine.check(&directory, wall(LIMIT)).unwrap());
    assert!(!quarantine.check(&directory, wall(LIMIT)).unwrap());
    assert!(quarantine.delay(wall(LIMIT)).unwrap() > Duration::ZERO);
    assert!(root.join(KEY).exists());
    assert!(root.join(ARCHIVE).exists());

    advance(&mut quarantine);
    let checked = wall(LIMIT + 10_000);
    assert!(quarantine.check(&directory, checked).unwrap());
    assert_eq!(quarantine.delay(checked), None);
    assert!(!quarantine.check(&directory, checked).unwrap());
    assert!(!inspect_index(&directory).unwrap());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    assert_eq!(directory.read_settings().unwrap().unwrap(), b"preserve");
}

#[test]
fn a_clock_change_or_file_replacement_invalidates_a_pending_expiry() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let path = root.join(ARCHIVE);
    fs::write(&path, b"old").unwrap();
    stamp(&path);
    let mut quarantine = Quarantine::default();

    assert!(!quarantine.check(&directory, wall(LIMIT)).unwrap());
    advance(&mut quarantine);
    assert!(!quarantine.check(&directory, wall(LIMIT - 1)).unwrap());
    assert_eq!(
        quarantine.delay(wall(LIMIT - 1)),
        Some(Duration::from_millis(1))
    );

    assert!(!quarantine.check(&directory, wall(LIMIT)).unwrap());
    advance(&mut quarantine);
    assert!(!quarantine.check(&directory, wall(LIMIT + 60_000)).unwrap());
    advance(&mut quarantine);

    fs::rename(&path, root.join("other")).unwrap();
    fs::write(&path, b"new").unwrap();
    stamp(&path);

    assert!(!quarantine.check(&directory, wall(LIMIT + 70_000)).unwrap());
    assert_eq!(fs::read(path).unwrap(), b"new");
    assert!(quarantine.delay(wall(LIMIT + 70_000)).unwrap() > Duration::ZERO);
}

#[test]
fn a_live_database_keeps_its_shared_key_and_sidecars_after_archive_expiry() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let key = directory.index_key().unwrap();
    let sealed = fs::read(root.join(KEY)).unwrap();
    let database = directory.database().unwrap();
    let archive = root.join(ARCHIVE);
    drop(Index::open(&database, [1; 32]).unwrap());
    fs::copy(&database, &archive).unwrap();
    stamp(&archive);
    assert_eq!(directory.database().unwrap(), database);

    let mut live = Index::open(&database, [1; 32]).unwrap();
    let before = fs::read(&database).unwrap();
    fs::write(root.join(SHM), b"active").unwrap();
    let mut quarantine = Quarantine::default();
    assert!(!quarantine.check(&directory, wall(LIMIT)).unwrap());
    advance(&mut quarantine);
    assert!(quarantine.check(&directory, wall(LIMIT + 10_000)).unwrap());

    assert!(!archive.exists());
    assert_eq!(fs::read(root.join(SHM)).unwrap(), b"active");
    assert_eq!(fs::read(root.join(KEY)).unwrap(), sealed);
    assert!(directory.index_key().unwrap() == key);
    assert_eq!(fs::read(&database).unwrap(), before);
    live.reconciled(LIMIT).unwrap();
    drop(live);
    drop(Index::open(&database, [1; 32]).unwrap());
}

#[test]
fn an_orphan_never_expires_automatically_without_a_quarantine() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let key = directory.index_key().unwrap();
    let database = root.join(DATABASE);
    drop(Index::open(&database, [1; 32]).unwrap());
    stamp(&database);
    let original = fs::read(&database).unwrap();
    let mut quarantine = Quarantine::default();

    let when = wall(LIMIT + RETENTION_MS);
    assert!(!quarantine.check(&directory, when).unwrap());
    assert_eq!(quarantine.delay(when), None);
    assert!(inspect_index(&directory).unwrap());
    assert!(directory.index_key().unwrap() == key);
    assert_eq!(fs::read(&database).unwrap(), original);
}

#[test]
fn newer_metadata_survives_an_incomplete_schema() {
    for column in ["format", "decoder"] {
        let fixture = Fixture::new();
        let (directory, root) = private(&fixture);
        let path = root.join(DATABASE);
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA user_version=1;
                 CREATE TABLE meta({column} INTEGER);
                 INSERT INTO meta VALUES(9)"
            ))
            .unwrap();
        let original = fs::read(&path).unwrap();

        assert_eq!(inspect_index(&directory), Err(HistoryError::NewerIndex));
        assert_eq!(clear_index(&directory), Err(HistoryError::NewerIndex));
        assert!(matches!(
            Index::open(&path, [1; 32]),
            Err(HistoryError::NewerIndex)
        ));
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[test]
fn a_busy_archive_disarms_the_timer_and_can_be_retried() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let key = directory.index_key().unwrap();
    let archive = root.join(ARCHIVE);
    fs::write(&archive, b"damaged").unwrap();
    stamp(&archive);
    fs::write(root.join(JOURNAL), b"journal").unwrap();
    let mut quarantine = Quarantine::default();
    assert!(!quarantine.check(&directory, wall(LIMIT)).unwrap());
    advance(&mut quarantine);

    let busy = File::open(&archive).unwrap();
    let checked = wall(LIMIT + 10_000);
    assert_eq!(
        quarantine.check(&directory, checked),
        Err(HistoryError::Unavailable)
    );
    drop(busy);

    assert_eq!(quarantine.delay(checked), None);
    assert!(directory.index_key().unwrap() == key);
    assert_eq!(fs::read(&archive).unwrap(), b"damaged");
    assert_eq!(fs::read(root.join(JOURNAL)).unwrap(), b"journal");

    assert!(!quarantine.check(&directory, checked).unwrap());
    advance(&mut quarantine);
    assert!(quarantine.check(&directory, wall(LIMIT + 20_000)).unwrap());
    assert!(!inspect_index(&directory).unwrap());
}

#[test]
fn a_live_newer_database_appearing_during_a_hold_is_untouched() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let key = directory.index_key().unwrap();
    let archive = root.join(ARCHIVE);
    fs::write(&archive, b"damaged").unwrap();
    stamp(&archive);
    let mut quarantine = Quarantine::default();
    assert!(!quarantine.check(&directory, wall(LIMIT)).unwrap());
    advance(&mut quarantine);

    let database = root.join(DATABASE);
    Connection::open(&database)
        .unwrap()
        .execute_batch("PRAGMA user_version=9")
        .unwrap();
    let original = fs::read(&database).unwrap();

    assert_eq!(clear_index(&directory), Err(HistoryError::NewerIndex));
    assert!(archive.exists());
    assert!(quarantine.check(&directory, wall(LIMIT + 10_000)).unwrap());
    assert!(!archive.exists());
    assert!(directory.index_key().unwrap() == key);
    assert_eq!(inspect_index(&directory), Err(HistoryError::NewerIndex));
    assert_eq!(fs::read(database).unwrap(), original);
}

#[test]
fn inspection_respects_long_unicode_profile_paths() {
    let fixture = Fixture::new();
    let mut root = std::env::temp_dir().join(fixture.0.file_name().unwrap());
    for _ in 0..3 {
        root.push("漢Ж".repeat(90));
    }
    fs::create_dir_all(&root).unwrap();
    let directory = Instance::at(&root.join("private"))
        .unwrap()
        .unwrap()
        .directory();
    let database = directory.database().unwrap();
    drop(Index::open(&database, [1; 32]).unwrap());

    assert!(inspect_index(&directory).unwrap());
    clear_index(&directory).unwrap();

    assert!(!database.exists());
    assert!(!inspect_index(&directory).unwrap());
}

#[test]
fn ambiguous_metadata_cannot_hide_a_newer_revision_during_cleanup() {
    for name in [DATABASE, ARCHIVE] {
        for column in ["format", "decoder"] {
            let fixture = Fixture::new();
            let (directory, root) = private(&fixture);
            let key = directory.index_key().unwrap();
            let path = root.join(name);
            Connection::open(&path)
                .unwrap()
                .execute_batch(&format!(
                    "PRAGMA user_version=1;
                     CREATE TABLE meta({column} INTEGER);
                     INSERT INTO meta VALUES(NULL),(1),(9)"
                ))
                .unwrap();
            stamp(&path);
            let original = fs::read(&path).unwrap();

            let inspection = inspect_index(&directory);
            let removal = clear_index(&directory);

            assert!(path.exists());
            assert_eq!(inspection, Err(HistoryError::NewerIndex));
            assert_eq!(removal, Err(HistoryError::NewerIndex));
            if name == ARCHIVE {
                let mut quarantine = Quarantine::default();
                assert_eq!(
                    quarantine.check(&directory, wall(LIMIT)),
                    Err(HistoryError::NewerIndex)
                );
                assert_eq!(quarantine.delay(wall(LIMIT)), None);
            }

            assert_eq!(fs::read(path).unwrap(), original);
            assert!(directory.index_key().unwrap() == key);
        }
    }
}

#[test]
fn ambiguous_metadata_does_not_authorize_an_unbounded_version_search_or_deletion() {
    let fixture = Fixture::new();
    let (directory, root) = private(&fixture);
    let path = root.join(DATABASE);
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "PRAGMA user_version=1;
             CREATE TABLE meta(format INTEGER, decoder INTEGER);
             WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<4096)
             INSERT INTO meta SELECT 1,1 FROM seq;
             INSERT INTO meta VALUES(1,9)",
        )
        .unwrap();
    let original = fs::read(&path).unwrap();

    assert_eq!(inspect_index(&directory), Err(HistoryError::Unavailable));
    assert_eq!(clear_index(&directory), Err(HistoryError::Unavailable));
    assert!(matches!(
        Index::open(&path, [1; 32]),
        Err(HistoryError::Unavailable)
    ));
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn damaged_old_metadata_still_allows_explicit_cleanup() {
    for rows in [
        "",
        "INSERT INTO meta VALUES(NULL)",
        "INSERT INTO meta VALUES(1),(1)",
    ] {
        let fixture = Fixture::new();
        let (directory, root) = private(&fixture);
        let path = root.join(DATABASE);
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA user_version=1; CREATE TABLE meta(decoder INTEGER); {rows}"
            ))
            .unwrap();

        assert!(matches!(
            Index::open(&path, [1; 32]),
            Err(HistoryError::RebuildRequired)
        ));
        assert!(inspect_index(&directory).unwrap());
        clear_index(&directory).unwrap();

        assert!(!path.exists());
        assert!(!inspect_index(&directory).unwrap());
    }
}

#[test]
fn unknown_revision_encodings_never_authorize_cleanup() {
    for (columns, values, expected) in [
        ("decoder TEXT", "'10'", HistoryError::NewerIndex),
        ("format TEXT", "'future'", HistoryError::Unavailable),
        ("decoder INTEGER", "x'FF'", HistoryError::Unavailable),
        ("format,decoder", "'future',9", HistoryError::NewerIndex),
    ] {
        let fixture = Fixture::new();
        let (directory, root) = private(&fixture);
        let path = root.join(DATABASE);
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "PRAGMA user_version=1;
                 CREATE TABLE meta({columns});
                 INSERT INTO meta VALUES({values})"
            ))
            .unwrap();
        let original = fs::read(&path).unwrap();

        let opened = Index::open(&path, [1; 32]);
        let inspected = inspect_index(&directory);
        let cleared = clear_index(&directory);

        assert!(path.exists(), "{values}");
        assert_eq!(opened.err(), Some(expected), "{values}");
        assert_eq!(inspected, Err(expected), "{values}");
        assert_eq!(cleared, Err(expected), "{values}");
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

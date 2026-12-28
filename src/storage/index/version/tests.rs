use std::fs;

use rusqlite::Connection;

use crate::domain::usage::HistoryError;
use crate::history_fixture::Fixture;
use crate::storage::index::Index;

#[test]
fn ambiguous_metadata_stops_live_reads_writes_and_reopen() {
    for (fields, expected) in [
        ("1,1,2", HistoryError::RebuildRequired),
        ("2,1,2", HistoryError::RebuildRequired),
        ("2,9,2", HistoryError::NewerIndex),
        ("1,1,9", HistoryError::NewerIndex),
        ("NULL,9,NULL", HistoryError::NewerIndex),
        ("NULL,NULL,9", HistoryError::NewerIndex),
        ("2,'future',1", HistoryError::Unavailable),
        ("2,x'FF',9", HistoryError::NewerIndex),
    ] {
        let files = Fixture::new();
        let path = files.0.join("usage.sqlite3");
        let mut index = Index::open(&path, [1; 32]).unwrap();
        index.reconciled(1).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "ALTER TABLE meta RENAME TO old;
                 CREATE TABLE meta AS SELECT * FROM old;
                 DROP TABLE old;
                 INSERT INTO meta(id,format,decoder) VALUES({fields})"
            ))
            .unwrap();
        let original = fs::read(&path).unwrap();

        let read = index.next_at(0);
        let write = index.reconciled(2);
        drop(index);

        assert_eq!(write, Err(expected), "{fields}");
        assert_eq!(read, Err(expected), "{fields}");
        assert_eq!(
            Index::open(&path, [1; 32]).err(),
            Some(expected),
            "{fields}"
        );
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[test]
fn ambiguous_metadata_protects_newer_records_even_without_a_current_schema_version() {
    for header in [0, 1] {
        for column in ["decoder", "format"] {
            let files = Fixture::new();
            let path = files.0.join("usage.sqlite3");
            Connection::open(&path)
                .unwrap()
                .execute_batch(&format!(
                    "PRAGMA user_version={header};
                     CREATE TABLE meta({column} INTEGER);
                     INSERT INTO meta VALUES(1),(NULL),(9)"
                ))
                .unwrap();
            let original = fs::read(&path).unwrap();

            let result = Index::open(&path, [1; 32]);

            assert_eq!(result.err(), Some(HistoryError::NewerIndex));
            assert_eq!(fs::read(path).unwrap(), original);
        }
    }
}

#[test]
fn signed_user_version_cannot_downgrade_a_high_header_revision() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let mut index = Index::open(&path, [1; 32]).unwrap();
    index.db.execute_batch("PRAGMA user_version=-1").unwrap();
    let original = fs::read(&path).unwrap();

    assert_eq!(index.reconciled(1), Err(HistoryError::NewerIndex));
    drop(index);

    assert_eq!(
        Index::open(&path, [1; 32]).err(),
        Some(HistoryError::NewerIndex)
    );
    assert_eq!(fs::read(path).unwrap(), original);
}

use std::fs;
use std::process::Command;

use super::*;
use crate::domain::usage::{Batch, Counters, Fact, Gap, Issue, RETENTION_MS};
use crate::history_fixture::Fixture;

const NOW: i64 = 1_798_330_000_000;

fn batch(size: u32) -> Batch {
    let facts = (0..size)
        .map(|id| {
            let mut response = [3; 32];
            response[0..4].copy_from_slice(&id.to_le_bytes());
            Fact {
                response,
                at_ms: NOW - 1,
                model: [4; 32],
                counts: Counters {
                    input: 20,
                    total: 25,
                    output: 5,
                    ..Counters::default()
                },
            }
        })
        .collect();
    let issues = vec![Issue::new(Gap::InvalidRecord, Some(NOW - 1))];

    Batch { facts, issues }
}

fn update(batch: &Batch) -> Update<'_> {
    Update {
        source: [5; 32],
        previous: None,
        next: Checkpoint {
            generation: 1,
            stamp: Stamp {
                length: 10_000,
                modified: 8,
                compressed: false,
            },
            offset: 10_000,
            boundary: [3; 32],
            state: ScanState::Complete,
        },
        batch,
        now_ms: NOW,
    }
}

fn counts(index: &Index) -> (u64, u64, u64) {
    index
        .db
        .query_row(
            "SELECT (SELECT count(*) FROM source), (SELECT count(*) FROM fact),
          (SELECT count(*) FROM gap)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
}

impl Index {
    // Exit the disposable test process without running Rust destructors on either side of COMMIT.
    pub(crate) fn exit_at_commit(&mut self, update: Update<'_>, before: bool) -> ! {
        self.db.execute_batch("PRAGMA cache_size=1").unwrap();
        self.commit(update, &|| {
            if before {
                std::process::exit(51);
            }
            false
        })
        .unwrap()
        .unwrap();
        std::process::exit(52);
    }

    pub(crate) fn prevent_growth(&self) {
        let pages: i64 = self
            .db
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .unwrap();
        let limit: i64 = self
            .db
            .pragma_update_and_check(None, "max_page_count", pages, |row| row.get(0))
            .unwrap();
        assert_eq!(limit, pages);
    }
}

#[test]
fn crash_recovery_observes_either_all_or_none_of_a_batch() {
    const PHASE: &str = "WINPROMPT_TEST_COMMIT_PHASE";
    if let Ok(phase) = std::env::var(PHASE) {
        let directory = Fixture::child_root();
        let mut index = Index::open(&directory.join("crash.sqlite3"), [1; 32]).unwrap();
        index.exit_at_commit(update(&batch(256)), phase == "before");
    }

    for (phase, expected) in [("before", 51), ("after", 52)] {
        let files = Fixture::new();
        let run = Command::new(std::env::current_exe().unwrap())
            .current_dir(&files.0)
            .env(PHASE, phase)
            .args([
                "--exact",
                "storage::index::tests::crash_recovery_observes_either_all_or_none_of_a_batch",
            ])
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(expected));

        let mut reopened = Index::open(&files.0.join("crash.sqlite3"), [1; 32]).unwrap();

        if phase == "before" {
            assert_eq!(counts(&reopened), (0, 0, 0));
            assert!(reopened.checkpoint([5; 32], NOW).unwrap().is_none());
        } else {
            assert_eq!(counts(&reopened), (1, 256, 1));
            let checkpoint = reopened.checkpoint([5; 32], NOW).unwrap().unwrap();
            assert_eq!(checkpoint.offset, 10_000);
        }
    }
}

#[test]
fn disk_full_rolls_back_counters_gaps_and_checkpoint() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let mut index = Index::open(&path, [1; 32]).unwrap();
    let initial = batch(1);
    index.commit(update(&initial), &|| false).unwrap().unwrap();
    let previous = index.checkpoint([5; 32], NOW).unwrap();
    index.prevent_growth();

    let changes = batch(256);
    let mut edit = update(&changes);
    edit.previous = previous;
    edit.next.generation = 2;
    let result = index.commit(edit, &|| false);

    assert!(matches!(result, Err(HistoryError::DiskFull)));
    drop(index);
    let mut restored = Index::open(&path, [1; 32]).unwrap();
    assert_eq!(counts(&restored), (1, 1, 1));
    assert!(restored.checkpoint([5; 32], NOW).unwrap() == previous);
}

#[test]
fn cancellation_and_obsolete_source_generation_cannot_advance_state() {
    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    let records = batch(20);

    assert!(index.commit(update(&records), &|| true).unwrap().is_none());
    assert_eq!(counts(&index), (0, 0, 0));

    index.commit(update(&records), &|| false).unwrap().unwrap();
    assert!(
        index
            .commit(update(&batch(40)), &|| false)
            .unwrap()
            .is_none()
    );
    assert_eq!(counts(&index), (1, 20, 1));
}

#[test]
fn only_the_current_archive_read_error_can_request_replay() {
    fn failed(batch: &Batch) -> Update<'_> {
        let mut attempt = update(batch);
        attempt.next.stamp.compressed = true;
        attempt.next.state = ScanState::Damaged;
        attempt.next.offset = 0;
        attempt
    }

    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    let unreadable = Batch {
        issues: vec![Issue::new(Gap::Unreadable, None)],
        ..Batch::default()
    };
    let corrupt = Batch {
        issues: vec![Issue::new(Gap::Archive, None)],
        ..Batch::default()
    };
    let source = failed(&unreadable).source;
    index
        .commit(failed(&unreadable), &|| false)
        .unwrap()
        .unwrap();
    let interrupted = index.checkpoint(source, NOW).unwrap().unwrap();
    assert_eq!(interrupted.state, ScanState::Unreadable);

    let mut other = failed(&corrupt);
    other.source = [6; 32];
    index.commit(other, &|| false).unwrap().unwrap();
    let unrelated = index.checkpoint([6; 32], NOW).unwrap().unwrap();
    assert_eq!(unrelated.state, ScanState::Damaged);

    let mut plain = failed(&unreadable);
    plain.source = [7; 32];
    plain.next.stamp.compressed = false;
    index.commit(plain, &|| false).unwrap().unwrap();
    let original = index.checkpoint([7; 32], NOW).unwrap().unwrap();
    assert_eq!(original.state, ScanState::Damaged);

    let clean = Batch::default();
    let mut repaired = failed(&clean);
    repaired.previous = Some(interrupted);
    repaired.next.state = ScanState::Complete;
    assert!(index.commit(repaired, &|| true).unwrap().is_none());
    assert!(index.checkpoint(source, NOW).unwrap() == Some(interrupted));
    assert_eq!(counts(&index), (3, 0, 3));

    // Keep the older issue until clean completion, but do not use it to
    // restart a later generation that actually hit a zstd error or budget.
    let retry = || {
        let mut attempt = failed(&corrupt);
        attempt.previous = Some(interrupted);
        attempt.next.generation += 1;
        attempt.next.stamp.modified += 1;
        attempt
    };
    index.commit(retry(), &|| false).unwrap().unwrap();
    let latest = index.checkpoint(source, NOW).unwrap().unwrap();

    assert_eq!(latest.generation, 2);
    assert_eq!(latest.state, ScanState::Damaged);
    assert!(index.commit(retry(), &|| false).unwrap().is_none());
    assert_eq!(counts(&index), (3, 0, 4));
}

#[test]
fn an_archive_retry_cannot_commit_over_a_partially_pruned_source() {
    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    let mut data = Batch::default();
    data.issues.push(Issue::new(Gap::Unreadable, None));
    for id in 0_u32..300 {
        let mut related = [0; 32];
        related[..4].copy_from_slice(&id.to_le_bytes());
        data.issues.push(Issue {
            reason: Gap::Unmatched,
            at_ms: None,
            reference: Some(related),
        });
    }
    let mut failed = update(&data);
    failed.next.stamp.compressed = true;
    failed.next.state = ScanState::Damaged;
    failed.next.offset = 0;
    let source = failed.source;
    index.commit(failed, &|| false).unwrap().unwrap();
    let previous = index.checkpoint(source, NOW).unwrap();

    assert!(index.prune(NOW + 1, true, PAGE).unwrap().more);
    let remaining = counts(&index);
    assert!(matches!(remaining, (1, 0, 1..301)));
    let records = batch(1);
    let mut retry = update(&records);
    retry.previous = previous;
    retry.next.stamp.compressed = true;

    assert!(index.commit(retry, &|| false).unwrap().is_none());
    assert_eq!(counts(&index), remaining);
}

#[test]
fn incompatible_database_or_key_is_never_silently_adopted() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let mut index = Index::open(&path, [1; 32]).unwrap();
    index
        .commit(update(&batch(10)), &|| false)
        .unwrap()
        .unwrap();
    drop(index);

    assert!(matches!(
        Index::open(&path, [2; 32]),
        Err(HistoryError::RebuildRequired)
    ));
    let index = Index::open(&path, [1; 32]).unwrap();
    assert_eq!(counts(&index), (1, 10, 1));
    index.db.execute_batch("PRAGMA user_version=9").unwrap();
    drop(index);
    let original = fs::read(&path).unwrap();

    assert!(matches!(
        Index::open(&path, [1; 32]),
        Err(HistoryError::NewerIndex)
    ));
    assert_eq!(fs::read(&path).unwrap(), original);

    let broken = files.0.join("broken.sqlite3");
    fs::write(&broken, b"synthetic invalid SQLite file").unwrap();
    assert!(matches!(
        Index::open(&broken, [1; 32]),
        Err(HistoryError::RebuildRequired)
    ));
}

#[test]
fn retention_keeps_active_cursors_and_excludes_expired_replay() {
    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    let mut records = batch(2);
    records.facts[0].at_ms = NOW - RETENTION_MS - 1;
    records
        .issues
        .push(Issue::new(Gap::InvalidRecord, Some(NOW - RETENTION_MS - 1)));
    index.commit(update(&records), &|| false).unwrap().unwrap();

    assert_eq!(counts(&index), (1, 1, 1));
    let later = NOW + RETENTION_MS + 1;
    index.checkpoint([5; 32], later).unwrap();
    index.reconciled(later).unwrap();
    assert!(!index.prune(later - RETENTION_MS, true, PAGE).unwrap().more);

    assert_eq!(counts(&index), (1, 0, 0));
    assert!(!index.prune(later + 1, true, PAGE).unwrap().more);
    assert_eq!(counts(&index), (0, 0, 0));
}

#[test]
fn quota_of_signed_integer_columns_is_checked_before_insertion() {
    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    let mut records = batch(1);
    records.facts[0].counts = Counters {
        input: i64::MAX as u64,
        output: 1,
        total: i64::MAX as u64 + 1,
        ..Counters::default()
    };

    let result = index.commit(update(&records), &|| false);

    assert!(matches!(result, Err(HistoryError::Unavailable)));
    assert_eq!(counts(&index), (0, 0, 0));
}

#[test]
fn scope_is_verified_inside_each_read_or_write_transaction() {
    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    index.commit(update(&batch(1)), &|| false).unwrap().unwrap();
    index
        .db
        .execute("UPDATE meta SET scope=?1", [[9_u8; 32]])
        .unwrap();

    let read = index.page(Cursor::from_ms(0), NOW);
    let write = index.commit(update(&batch(2)), &|| false);

    assert!(matches!(read, Err(HistoryError::RebuildRequired)));
    assert!(matches!(write, Err(HistoryError::RebuildRequired)));
    assert!(matches!(
        index.checkpoint([5; 32], NOW),
        Err(HistoryError::RebuildRequired)
    ));
    assert_eq!(counts(&index), (1, 1, 1));
}

#[test]
fn exact_lower_bound_excludes_every_fact_one_millisecond_before_it() {
    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    let mut records = batch(3);
    records.facts[0].at_ms = NOW - 1;
    records.facts[1].at_ms = NOW;
    records.facts[2].at_ms = NOW + 1;
    index.commit(update(&records), &|| false).unwrap().unwrap();

    let page = index.page(Cursor::from_ms(NOW), NOW + 1).unwrap();

    assert_eq!(page.facts.len(), 1);
    assert_eq!(page.facts[0].fact.at_ms, NOW);
}

#[test]
fn obsolete_decoder_requires_a_clean_rebuild_without_rewriting_the_index() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let mut index = Index::open(&path, [1; 32]).unwrap();
    index.commit(update(&batch(1)), &|| false).unwrap().unwrap();
    index
        .db
        .execute("UPDATE meta SET decoder=?1", [DECODER - 1])
        .unwrap();
    drop(index);
    let unchanged = fs::read(&path).unwrap();

    let opened = Index::open(&path, [1; 32]);

    assert!(matches!(opened, Err(HistoryError::RebuildRequired)));
    assert_eq!(fs::read(path).unwrap(), unchanged);
}

#[test]
fn alternate_times_are_paged_idempotently_and_expire_with_the_fact() {
    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    let seed = batch(1).facts[0];
    let mut previous = None;

    for start in [0, 150, 0, 150] {
        let facts = (start..start + 150)
            .map(|offset| Fact {
                at_ms: NOW - 1 - offset,
                ..seed
            })
            .collect();
        let data = Batch {
            facts,
            issues: Vec::new(),
        };
        let mut edit = update(&data);
        edit.previous = previous;
        previous = Some(edit.next);
        index.commit(edit, &|| false).unwrap().unwrap();
    }

    let mut cursor = Some(Cursor::from_ms(NOW - RETENTION_MS));
    let mut facts = Vec::new();
    let mut alternate = Vec::new();
    while let Some(current) = cursor.take() {
        let page = index.page(current, NOW).unwrap();
        assert!(page.gaps.len() <= PAGE);
        facts.extend(page.facts);
        alternate.extend(page.gaps);
        cursor = page.next;
    }

    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].fact.at_ms, NOW - 300);
    assert!(facts[0].attribution);
    assert_eq!(alternate.len(), 299);
    assert!(
        alternate
            .iter()
            .all(|(reason, _)| *reason == Gap::Attribution)
    );

    let before = index.db.total_changes();
    assert!(index.prune(NOW + 1, true, PAGE).unwrap().more);
    assert_eq!(index.db.total_changes() - before, PAGE as u64);
    assert_eq!(counts(&index), (1, 1, 0));
    drop(index);

    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    assert!(!index.prune(NOW + 1, true, PAGE).unwrap().more);
    assert_eq!(counts(&index), (0, 0, 0));
    for sql in [
        "SELECT count(*) FROM source_day",
        "SELECT count(*) FROM alternate_time",
    ] {
        let remaining: i64 = index.db.query_row(sql, [], |row| row.get(0)).unwrap();
        assert_eq!(remaining, 0);
    }
}

#[test]
fn fresh_indexes_keep_a_full_rollback_journal_with_smaller_pages() {
    let files = Fixture::new();
    let index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();

    let value = |sql| {
        index
            .db
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let journal: String = index
        .db
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();

    assert_eq!(journal, "delete");
    assert_eq!(value("PRAGMA synchronous"), 2);
    assert_eq!(value("PRAGMA page_size"), 2048);
    assert_eq!(value("PRAGMA cache_size"), -1024);
    assert_eq!(value("PRAGMA foreign_keys"), 1);
    assert_eq!(value("PRAGMA secure_delete"), 1);
}

#[test]
fn an_existing_response_ordered_index_still_opens_and_deduplicates() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let seed = Connection::open(&path).unwrap();
    seed.execute_batch("PRAGMA page_size = 4096; VACUUM;")
        .unwrap();
    drop(seed);

    let mut original = Index::open(&path, [1; 32]).unwrap();
    original
        .db
        .execute_batch(
            "DROP TABLE fact;
             CREATE TABLE fact (
                 response BLOB PRIMARY KEY, at_ms INTEGER, attribution INTEGER, model BLOB,
                 input INTEGER, reads INTEGER, writes INTEGER, output INTEGER, reasoning INTEGER,
                 total INTEGER, conflict INTEGER
             ) STRICT, WITHOUT ROWID;
             CREATE INDEX fact_time ON fact(at_ms);",
        )
        .unwrap();
    let records = batch(10);
    let initial = update(&records);
    let cursor = initial.next;
    original.commit(initial, &|| false).unwrap().unwrap();
    drop(original);

    let mut restored = Index::open(&path, [1; 32]).unwrap();
    let mut replay = update(&records);
    replay.previous = Some(cursor);
    let delta = restored.commit(replay, &|| false).unwrap().unwrap();
    let page = restored.page(Cursor::from_ms(NOW - 1), NOW).unwrap();

    let size: i64 = restored
        .db
        .query_row("PRAGMA page_size", [], |row| row.get(0))
        .unwrap();
    assert_eq!(size, 4096);
    assert!(delta.added.is_empty());
    assert_eq!(page.facts.len(), 10);
    assert!(!restored.prune(NOW, true, PAGE).unwrap().more);
    assert_eq!(counts(&restored), (1, 0, 0));
}

#[test]
fn one_page_limits_all_foreign_key_children_even_across_a_restart() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let mut index = Index::open(&path, [1; 32]).unwrap();
    let mut records = batch(0);
    records.issues.clear();

    let mut previous = None;
    for chunk in 0..3 {
        records.issues = (0..200)
            .map(|n| {
                let mut reference = [7; 32];
                reference[..4].copy_from_slice(&(chunk * 200_u32 + n).to_le_bytes());
                Issue {
                    reason: Gap::Unmatched,
                    at_ms: None,
                    reference: Some(reference),
                }
            })
            .collect();
        let mut next = update(&records);
        next.previous = previous;
        previous = Some(next.next);
        index.commit(next, &|| false).unwrap().unwrap();
    }

    let tx = index.db.transaction().unwrap();
    for day in 1..=600 {
        tx.execute(
            "INSERT INTO source_day(source_key,generation,day_ms) VALUES(?1,1,?2)",
            params![[5_u8; 32], NOW + day * DAY_MS],
        )
        .unwrap();
    }
    tx.commit().unwrap();

    let before = NOW + 1;
    assert!(!index.prune(before, false, PAGE).unwrap().more);
    assert_eq!(counts(&index), (1, 0, 600));

    let start = index.db.total_changes();
    assert!(index.prune(before, true, PAGE).unwrap().more);
    assert_eq!(index.db.total_changes() - start, PAGE as u64);
    drop(index);

    let mut index = Index::open(&path, [1; 32]).unwrap();
    let checkpoint = index.checkpoint([5; 32], NOW).unwrap().unwrap();
    assert_eq!(checkpoint.state, ScanState::Reading);
    assert_eq!(checkpoint.offset, 0);
    let mut pages = 0;
    loop {
        let start = index.db.total_changes();
        let more = index.prune(before, true, PAGE).unwrap().more;
        pages += 1;

        assert!((1..=PAGE as u64).contains(&(index.db.total_changes() - start)));
        if !more {
            break;
        }
    }

    assert_eq!(pages, 4);
    assert_eq!(counts(&index), (0, 0, 0));
    let days: i64 = index
        .db
        .query_row("SELECT count(*) FROM source_day", [], |row| row.get(0))
        .unwrap();
    assert_eq!(days, 0);
}

#[test]
fn pruning_keeps_earliest_retained_copy_and_quarantines_conflicts() {
    let files = Fixture::new();
    let mut index = Index::open(&files.0.join("usage.sqlite3"), [1; 32]).unwrap();
    let mut records = batch(3);
    records.issues.clear();
    for id in 0..3 {
        let mut later = Fact {
            at_ms: NOW,
            ..records.facts[id]
        };
        if id == 2 {
            later.model = [42; 32];
        }
        records.facts.push(later);
    }
    records.facts.push(Fact {
        at_ms: NOW + 1,
        ..records.facts[1]
    });
    index.commit(update(&records), &|| false).unwrap().unwrap();

    // One change left cannot split a promotion. Continue with a different
    // budget, keeping the correction from each committed page visible.
    let start = index.db.total_changes();
    let first = index.prune(NOW, true, 3).unwrap();
    assert!(first.promoted && first.more && first.full_fact_page);
    assert_eq!(index.db.total_changes() - start, 2);
    let page = index.prune(NOW, true, PAGE).unwrap();
    assert!(page.promoted && !page.more && !page.full_fact_page);
    let current = index.page(Cursor::from_ms(NOW), NOW + 2).unwrap();

    assert_eq!(current.facts.len(), 3);
    assert!(current.facts.iter().all(|row| row.fact.at_ms == NOW));
    assert!(!current.facts[0].attribution);
    assert!(current.facts[1].attribution);
    assert!(current.facts[2].conflict);
}

#[test]
fn an_interrupted_purge_rolls_back_the_source_and_its_coverage() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let mut index = Index::open(&path, [1; 32]).unwrap();
    let mut records = batch(1);
    records.issues[0].at_ms = None;
    index.commit(update(&records), &|| false).unwrap().unwrap();
    index
        .db
        .execute_batch(
            "CREATE TRIGGER stop_delete BEFORE DELETE ON gap
         BEGIN SELECT RAISE(ABORT,'test failure'); END;",
        )
        .unwrap();

    assert!(index.prune(NOW + 1, true, PAGE).is_err());
    drop(index);
    let mut reopened = Index::open(&path, [1; 32]).unwrap();

    assert_eq!(counts(&reopened), (1, 1, 1));
    let previous = reopened.checkpoint([5; 32], NOW).unwrap().unwrap();
    assert_eq!(previous.offset, 10_000);
    assert_eq!(previous.state, ScanState::Complete);
    reopened
        .db
        .execute_batch("DROP TRIGGER stop_delete")
        .unwrap();
    assert!(!reopened.prune(NOW + 1, true, PAGE).unwrap().more);
    assert_eq!(counts(&reopened), (0, 0, 0));
}

#[test]
fn resolving_diagnostics_yields_between_pages_and_survives_a_restart() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let mut index = Index::open(&path, [1; 32]).unwrap();
    let mut previous = None;
    let mut good = batch(1);
    good.issues.clear();

    for group in 0..6 {
        let mut diagnostics = Batch::default();
        for index in 0..200 {
            let at = Some(NOW - (group * 200 + index + 1));
            diagnostics.issues.push(if group % 2 == 0 {
                Issue::new(Gap::Legacy, at)
            } else {
                Issue {
                    reason: Gap::Unmatched,
                    at_ms: at,
                    reference: Some(good.facts[0].response),
                }
            });
        }
        let mut edit = update(&diagnostics);
        edit.previous = previous;
        previous = Some(edit.next);
        index.commit(edit, &|| false).unwrap().unwrap();
    }
    assert_eq!(counts(&index), (1, 0, 1_200));

    let mut edit = update(&good);
    edit.previous = previous;
    let before = index.db.total_changes();
    let delta = index.commit(edit, &|| false).unwrap().unwrap();
    assert!(delta.gaps_changed);
    assert!(index.db.total_changes() - before <= PAGE as u64);
    drop(index);

    let mut index = Index::open(&path, [1; 32]).unwrap();
    let mut pages = Some(Cursor::from_ms(NOW - RETENTION_MS));
    while let Some(cursor) = pages.take() {
        let before = index.db.total_changes();
        let page = index.page(cursor, NOW).unwrap();

        assert!(page.gaps.is_empty());
        assert!(index.db.total_changes() - before <= PAGE as u64);
        pages = page.next;
    }
    assert_eq!(counts(&index), (1, 1, 0));
}

#[test]
fn completing_a_replacement_with_many_source_days_defers_obsolete_rows() {
    let files = Fixture::new();
    let path = files.0.join("usage.sqlite3");
    let mut index = Index::open(&path, [1; 32]).unwrap();
    let mut previous = None;

    for group in 0..4 {
        let mut data = batch(200);
        data.issues.clear();
        for (i, fact) in data.facts.iter_mut().enumerate() {
            let id = group * 200 + i as i64;
            fact.response[..8].copy_from_slice(&id.to_le_bytes());
            fact.at_ms = NOW + id * DAY_MS;
            data.issues
                .push(Issue::new(Gap::InvalidRecord, Some(fact.at_ms)));
        }

        let mut edit = update(&data);
        edit.previous = previous;
        previous = Some(edit.next);
        index.commit(edit, &|| false).unwrap().unwrap();
    }

    let clean = Batch::default();
    let mut replacement = update(&clean);
    replacement.previous = previous;
    replacement.next.generation = 2;
    let before = index.db.total_changes();
    let delta = index.commit(replacement, &|| false).unwrap().unwrap();
    assert!(delta.gaps_changed);
    assert!(index.db.total_changes() - before <= PAGE as u64);
    drop(index);

    let mut index = Index::open(&path, [1; 32]).unwrap();
    let mut pages = Some(Cursor::from_ms(NOW - RETENTION_MS));
    while let Some(cursor) = pages.take() {
        let before = index.db.total_changes();
        let page = index.page(cursor, NOW).unwrap();

        assert!(page.gaps.is_empty());
        assert!(index.db.total_changes() - before <= PAGE as u64);
        pages = page.next;
    }
    assert_eq!(counts(&index), (1, 800, 0));
    let days: i64 = index
        .db
        .query_row("SELECT count(*) FROM source_day", [], |row| row.get(0))
        .unwrap();
    assert_eq!(days, 0);
}

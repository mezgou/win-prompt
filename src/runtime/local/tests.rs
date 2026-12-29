use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use super::*;
use crate::domain::usage::{Batch, Totals};
use crate::history_fixture::Fixture;
use crate::usage::reader::{MAX_RECORDS, SLICE};

const SAMPLE: &str = include_str!("../../../tests/fixtures/rollout-0.180.0.jsonl");
const NAME: &str = "rollout-2026-12-27T01-00-00-11111111-0000-7000-a000-123456789abc.jsonl";

fn now() -> Timestamp {
    "2026-12-27T02:00:00Z".parse().unwrap()
}

fn record(id: usize) -> String {
    let line = SAMPLE.lines().next().unwrap();
    format!(
        "{}\n",
        line.replace(
            "resp_PRIVATE_SENTINEL",
            &format!("PRIVATE_SENTINEL_{id:06}")
        )
    )
}

struct Files {
    fixture: Fixture,
    home: PathBuf,
    database: PathBuf,
    file: PathBuf,
}

impl Files {
    fn new() -> Self {
        let fixture = Fixture::new();
        let home = fixture.0.join("home_PRIVATE_SENTINEL");
        let file = home.join("sessions/2026/12/27").join(NAME);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let database = fixture.0.join("usage.sqlite3");

        Self {
            fixture,
            home,
            database,
            file,
        }
    }

    fn open(&self) -> History {
        History::open(&self.home, &self.database, [2; 32], now(), TimeZone::UTC).unwrap()
    }

    fn append(&self, text: &str) {
        let mut file = OpenOptions::new().append(true).open(&self.file).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn archive(&self, text: &str) -> PathBuf {
        let archive = self.file.with_extension("jsonl.zst");
        let encoded = zstd::stream::encode_all(text.as_bytes(), 3).unwrap();
        fs::write(&archive, encoded).unwrap();
        archive
    }

    fn verify_private(&self) {
        let sentinel = b"PRIVATE_SENTINEL";
        for entry in self.fixture.0.read_dir().unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let bytes = fs::read(&path).unwrap();
                assert!(!bytes.windows(sentinel.len()).any(|part| part == sentinel));
            }
        }
    }
}

fn settle_at(history: &mut History, when: Timestamp) -> [UsageSnapshot; 3] {
    for _ in 0..10_000 {
        if !history.busy() {
            return history.snapshot();
        }

        history.step(when, || false).unwrap();
    }

    panic!("index failed to converge")
}

fn settle(history: &mut History) -> UsageSnapshot {
    let [today, _, _] = settle_at(history, now());
    today
}

fn total(history: &mut History) -> Totals {
    settle(history).totals.unwrap()
}

impl History {
    /// Stage a real append for a storage fault. Coalesce reader yields so a slow machine
    /// still attempts enough inserts in one transaction to require another SQLite page.
    pub(in crate::runtime) fn with_append(
        &mut self,
        path: PathBuf,
        facts: usize,
        commit: impl FnOnce(&mut Index, Update<'_>),
    ) {
        self.begin(path, true).unwrap();
        let Work::Read(mut task, _) = self.queue.next(false) else {
            panic!("expected an append to a committed source");
        };
        assert!(task.previous.is_some());
        let mut batch = Batch::default();
        let next = loop {
            let (next, slice) = task
                .reader
                .slice(&self.keys, MAX_RECORDS, &|| false)
                .unwrap()
                .unwrap();
            assert_eq!(next.state, ScanState::Reading);
            batch.facts.extend(slice.facts);
            batch.issues.extend(slice.issues);
            if batch.facts.len() >= facts {
                break next;
            }
        };
        let update = Update {
            source: task.key,
            previous: task.previous,
            next,
            batch: &batch,
            now_ms: self.retention_time(),
        };
        commit(&mut self.index, update);
    }
}

#[test]
fn empty_readable_history_is_distinct_from_missing_roots() {
    let files = Files::new();
    let mut history = files.open();

    let empty = settle(&mut history);
    fs::rename(files.home.join("sessions"), files.home.join("other")).unwrap();
    history.reconcile();
    let missing = settle(&mut history);

    assert_eq!(empty.totals.unwrap().tokens, 0);
    assert_eq!(empty.totals.unwrap().trillionths, Some(0));
    assert!(!empty.partial_history());
    assert_eq!(missing.gaps, [Gap::Missing]);
    assert!(missing.totals.is_none());
}

#[test]
fn committed_reference_survives_incremental_replay_and_keeps_secrets_out() {
    let files = Files::new();
    fs::write(&files.file, SAMPLE).unwrap();
    let mut history = files.open();

    let today = settle(&mut history);
    let initial = today.totals.unwrap();
    assert_eq!(
        (initial.tokens, initial.trillionths),
        (14_600, Some(46_300_000_000))
    );
    assert!(today.gaps.is_empty());

    files.append(SAMPLE);
    files.append(&record(2));
    for _ in 0..200 {
        history.changed(&files.file);
    }
    let grown = total(&mut history);

    assert_eq!(grown.tokens, 29_200);
    assert_eq!(grown.trillionths, Some(92_600_000_000));
    drop(history);
    assert_eq!(total(&mut files.open()), grown);
    files.verify_private();
}

#[test]
fn incomplete_lines_wait_for_newline_and_survive_restart() {
    let files = Files::new();
    let first = record(1);
    fs::write(&files.file, &first[..100]).unwrap();

    let pending = settle(&mut files.open());
    assert!(pending.totals.is_none());
    assert_eq!(pending.gaps, [Gap::PendingLine]);

    let mut history = files.open();
    files.append(&first[100..]);
    history.changed(&files.file);
    let complete = settle(&mut history);

    assert_eq!(complete.totals.unwrap().tokens, 14_600);
    assert!(complete.gaps.is_empty());
}

#[test]
fn truncation_replacement_and_changed_boundaries_start_new_scan_generations() {
    let files = Files::new();
    let mut history = files.open();
    fs::write(&files.file, record(1)).unwrap();
    assert_eq!(total(&mut history).tokens, 14_600);

    fs::write(&files.file, record(2) + &record(3)).unwrap();
    history.changed(&files.file);
    assert_eq!(total(&mut history).tokens, 3 * 14_600);

    fs::write(&files.file, record(4)).unwrap();
    history.changed(&files.file);
    assert_eq!(total(&mut history).tokens, 4 * 14_600);

    let stamp = files.file.metadata().unwrap().modified().unwrap();
    fs::rename(&files.file, files.file.with_extension("old")).unwrap();
    let mut replacement = fs::File::create(&files.file).unwrap();
    replacement.write_all(record(5).as_bytes()).unwrap();
    replacement.set_modified(stamp).unwrap();
    drop(replacement);
    assert_eq!(files.file.metadata().unwrap().modified().unwrap(), stamp);

    history.reconcile();
    assert_eq!(total(&mut history).tokens, 5 * 14_600);
}

#[test]
fn malformed_lines_oversize_and_missing_prices_keep_only_valid_evidence() {
    let files = Files::new();
    let invalid = record(0).replace(":4000,", ":-1,");
    let unknown = record(1).replace("gpt-6-sol", "PRIVATE_SENTINEL");
    fs::write(&files.file, "x".repeat(8 * 1024 * 1024 + 1) + "\n").unwrap();
    files.append(&invalid);

    let mut history = files.open();
    assert!(settle(&mut history).totals.is_none());
    files.append(&unknown);
    history.changed(&files.file);
    let unpriced = total(&mut history);
    assert_eq!(unpriced.tokens, 14_600);
    assert_eq!(unpriced.priced_tokens, 0);
    assert_eq!(unpriced.trillionths, None);

    files.append(&record(2));
    history.changed(&files.file);
    let result = settle(&mut history);
    drop(history);

    assert!(result.gaps.contains(&Gap::Oversize));
    assert!(result.gaps.contains(&Gap::InvalidRecord));
    assert!(result.partial_pricing());
    let totals = result.totals.unwrap();
    assert_eq!(totals.tokens, 29_200);
    assert_eq!(totals.priced_tokens, 14_600);
    assert_eq!(totals.trillionths, Some(46_300_000_000));
    files.verify_private();
}

#[test]
fn conflicts_quarantine_the_response_and_replayed_timestamps_use_the_earliest_date() {
    let files = Files::new();
    let earlier = record(1).replace("2026-12-27", "2026-12-26");
    let wrong = record(2).replace("gpt-6-sol", "gpt-6.2-sol");
    fs::write(
        &files.file,
        record(1) + &earlier + &record(2) + &wrong + &record(3),
    )
    .unwrap();

    let [today, week, month] = settle_at(&mut files.open(), now());

    assert_eq!(today.totals.unwrap().tokens, 14_600);
    assert_eq!(week.totals.unwrap().tokens, 29_200);
    assert_eq!(month.totals.unwrap(), week.totals.unwrap());
    assert!(today.gaps.contains(&Gap::Conflict));
    assert!(today.gaps.contains(&Gap::Attribution));
}

#[test]
fn legacy_and_unmatched_events_never_supply_totals() {
    let files = Files::new();
    let mut history = files.open();
    let diagnostics = SAMPLE
        .lines()
        .skip(3)
        .take(2)
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&files.file, diagnostics + "\n").unwrap();

    let incomplete = settle(&mut history);

    assert!(incomplete.gaps.contains(&Gap::Legacy));
    assert!(incomplete.gaps.contains(&Gap::Unmatched));
    assert!(incomplete.totals.is_none());

    files.append(SAMPLE);
    history.changed(&files.file);
    let paired = settle(&mut history);

    assert_eq!(paired.totals.unwrap().tokens, 14_600);
    assert!(paired.gaps.is_empty());
}

#[test]
fn plain_sibling_wins_and_archives_replay_across_moves() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    files.archive(&(record(1) + &record(2)));
    let mut history = files.open();

    assert_eq!(total(&mut history).tokens, 14_600);

    let archived = files.home.join("archived_sessions");
    fs::create_dir(&archived).unwrap();
    fs::rename(&files.file, archived.join(NAME)).unwrap();
    history.reconcile();
    let result = settle(&mut history);

    assert_eq!(result.totals.unwrap().tokens, 29_200);
    assert!(result.gaps.is_empty());
}

#[test]
fn a_transient_archive_read_failure_recovers_without_a_file_change() {
    let files = Files::new();
    // Separate frames keep the archive larger than the reader's input buffer.
    let archive = files.file.with_extension("jsonl.zst");
    let mut encoded = Vec::new();
    for n in 0..768 {
        encoded.extend(zstd::stream::encode_all(record(n).as_bytes(), 1).unwrap());
    }
    fs::write(&archive, &encoded).unwrap();
    let lease = fs::File::open(&archive).unwrap();
    let stamp = lease.metadata().unwrap().modified().unwrap();
    let mut history = files.open();
    while history.snapshot()[0].totals.is_none() {
        assert!(history.busy());
        history.step(now(), || false).unwrap();
    }

    // A Windows byte-range lock denies reads from the other handle, even
    // though open and metadata operations still succeed.
    lease.try_lock().unwrap();
    let partial = settle(&mut history);
    assert_eq!(partial.gaps, [Gap::Unreadable]);
    assert!((1..768 * 14_600).contains(&partial.totals.unwrap().tokens));
    assert_eq!(history.delay(now()), None);

    let db = rusqlite::Connection::open(&files.database).unwrap();
    let rows = || {
        db.query_row(
            "SELECT (SELECT count(*) FROM gap), (SELECT count(*) FROM source_day)",
            [],
            |row| Ok((row.get::<_, usize>(0)?, row.get::<_, usize>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(rows(), (1, 1));
    history.reconcile();
    assert_eq!(settle(&mut history), partial);
    assert_eq!(rows(), (1, 1));

    // Interrupt three replays after the reader has had a slice of the
    // prefix. The confirmed facts and diagnostics must stay bounded.
    let mut previous = partial.totals.unwrap().tokens;
    for _ in 0..3 {
        lease.unlock().unwrap();
        history.begin(archive.clone(), false).unwrap();
        history.step(now(), || false).unwrap();
        lease.try_lock().unwrap();
        let retry = settle(&mut history);

        assert_eq!(retry.gaps, [Gap::Unreadable]);
        let observed = retry.totals.unwrap().tokens;
        assert!((previous..768 * 14_600).contains(&observed));
        previous = observed;
        assert_eq!(history.delay(now()), None);
        assert_eq!(rows(), (1, 1));
    }
    lease.unlock().unwrap();

    history.reconcile();
    let recovered = settle(&mut history);

    assert!(recovered.gaps.is_empty());
    let totals = recovered.totals.unwrap();
    assert_eq!(totals.tokens, 768 * 14_600);
    assert_eq!(totals.trillionths, Some(768 * 46_300_000_000));
    assert_eq!(rows(), (0, 1));
    assert_eq!(history.delay(now()), None);
    drop(history);
    assert_eq!(settle(&mut files.open()), recovered);
    assert_eq!(lease.metadata().unwrap().modified().unwrap(), stamp);
    assert_eq!(fs::read(&archive).unwrap(), encoded);
    files.verify_private();
}

#[test]
fn an_unreadable_archive_is_retried_on_restart() {
    let files = Files::new();
    let archive = files.archive(&record(1));
    let lease = fs::File::open(&archive).unwrap();
    lease.try_lock().unwrap();
    let mut history = files.open();

    let blocked = settle(&mut history);
    assert_eq!(blocked.gaps, [Gap::Unreadable]);
    assert!(blocked.totals.is_none());
    assert_eq!(history.delay(now()), None);
    drop(history);
    lease.unlock().unwrap();

    let recovered = settle(&mut files.open());

    assert!(recovered.gaps.is_empty());
    assert_eq!(recovered.totals.unwrap().tokens, 14_600);
}

#[test]
fn full_archive_replay_keeps_a_pending_line_without_a_stale_read_error() {
    for restart in [false, true] {
        let files = Files::new();
        let archive = files.archive(&(record(1).repeat(300) + record(2).trim_end()));
        let lease = fs::File::open(&archive).unwrap();
        lease.try_lock().unwrap();
        let mut history = files.open();
        assert_eq!(settle(&mut history).gaps, [Gap::Unreadable]);

        lease.unlock().unwrap();
        history.reconcile();
        if restart {
            // Interrupt an in-progress replay after its first committed slice.
            while history.snapshot()[0].totals.is_none() {
                assert!(history.busy());
                history.step(now(), || false).unwrap();
            }
            assert!(history.busy());
            drop(history);
            history = files.open();
        }
        let pending = settle(&mut history);

        assert_eq!(pending.totals.unwrap().tokens, 14_600);
        assert_eq!(pending.gaps, [Gap::PendingLine], "restart={restart}");
        assert_eq!(history.delay(now()), None);
        drop(history);
        assert_eq!(settle(&mut files.open()), pending);
    }
}

#[test]
fn archive_replay_rechecks_even_a_matching_prefix_offset() {
    use crate::domain::usage::{Batch, Checkpoint, Issue};

    let files = Files::new();
    let prefix = record(1) + &"\n".repeat(255);
    let archive = files.archive(&(prefix.clone() + &record(2)));
    let mut history = files.open();
    let (file, id) = history.home.source(&archive).unwrap();
    let metadata = file.metadata().unwrap();

    // Model an older checkpoint before an in-place rewrite with the same
    // stamp. The next 256 lines end at the very same decoded offset.
    let batch = Batch {
        issues: vec![
            Issue::new(Gap::Unreadable, None),
            Issue::new(Gap::InvalidRecord, None),
        ],
        ..Batch::default()
    };
    let failed = Update {
        source: history.keys.source(&id),
        previous: None,
        next: Checkpoint {
            generation: 1,
            stamp: Stamp {
                length: metadata.len(),
                modified: metadata.last_write_time(),
                compressed: true,
            },
            offset: prefix.len() as u64,
            boundary: history.keys.boundary(&[]),
            state: ScanState::Damaged,
        },
        batch: &batch,
        now_ms: now().as_millisecond(),
    };
    history.index.commit(failed, &|| false).unwrap().unwrap();
    drop(history);

    let recovered = settle(&mut files.open());

    assert_eq!(recovered.totals.unwrap().tokens, 29_200);
    assert_eq!(recovered.gaps, [Gap::InvalidRecord]);
}

#[test]
fn broken_zstd_reports_partial_coverage_until_the_file_changes() {
    let files = Files::new();
    let archive = files.archive(&record(1));
    let bytes = fs::read(&archive).unwrap();
    fs::write(&archive, &bytes[..bytes.len() - 3]).unwrap();
    let lease = fs::File::open(&archive).unwrap();
    lease.try_lock().unwrap();
    let mut history = files.open();
    assert_eq!(settle(&mut history).gaps, [Gap::Unreadable]);

    lease.unlock().unwrap();
    history.reconcile();
    let broken = settle(&mut history);
    assert!(broken.gaps.contains(&Gap::Archive));

    let db = rusqlite::Connection::open(&files.database).unwrap();
    let attempts = || {
        db.query_row("SELECT sum(occurrences) FROM gap", [], |row| {
            row.get::<_, u64>(0)
        })
        .unwrap()
    };
    assert_eq!(attempts(), 2);
    history.reconcile();
    assert_eq!(settle(&mut history), broken);
    assert_eq!(attempts(), 2);

    files.archive(&(record(1) + &record(2)));
    history.changed(&archive);
    let repaired = settle(&mut history);
    assert!(repaired.gaps.is_empty());
    assert_eq!(repaired.totals.unwrap().tokens, 29_200);
}

#[test]
fn revoked_scope_and_other_files_cannot_enter_the_index() {
    let files = Files::new();
    let outside = files.fixture.0.join(NAME);
    fs::write(&outside, record(1)).unwrap();
    fs::hard_link(&outside, &files.file).unwrap();
    let mut history = files.open();
    history.changed(&outside);
    history.changed(&files.home.join("sessions/../../").join(NAME));

    let refused = settle(&mut history);

    assert!(refused.totals.is_none());
    assert!(refused.gaps.contains(&Gap::Unreadable));

    fs::rename(&files.home, files.fixture.0.join("moved")).unwrap();
    fs::create_dir(&files.home).unwrap();
    history.reconcile();
    assert_eq!(
        history.step(now(), || false),
        Err(HistoryError::ScopeChanged)
    );
}

// Reach both batch floors without relying on the speed of the test disk.
fn stalled_budget() -> WriteBudget {
    let mut budget = WriteBudget::new();
    budget.completed(MAX_RECORDS, Duration::MAX, Duration::ZERO);
    budget.completed(MAX_RECORDS / 2, Duration::MAX, Duration::ZERO);
    budget
}

#[test]
fn write_budget_smooths_stalls_and_reserves_shorter_batches_for_waiting_files() {
    let mut budget = WriteBudget::new();
    assert_eq!(budget.rows(false), MAX_RECORDS);

    budget.completed(MAX_RECORDS, SLICE * 2, Duration::ZERO);
    assert_eq!(budget.rows(false), MAX_RECORDS * 3 / 4);
    budget.completed(budget.rows(false), Duration::MAX, Duration::ZERO);
    assert_eq!(budget.rows(false), MAX_RECORDS / 2);
    budget.completed(budget.rows(true), Duration::MAX, Duration::ZERO);
    assert_eq!(budget.rows(true), MAX_RECORDS / 4);

    for _ in 0..10 {
        budget.completed(budget.rows(true), Duration::ZERO, Duration::ZERO);
    }
    assert_eq!(budget.rows(true), MAX_RECORDS);
}

#[test]
fn quiet_writes_keep_a_separate_limit_for_the_next_live_append() {
    let mut budget = WriteBudget::new();

    // Five milliseconds of preparation and a ten-millisecond commit leave
    // room to amortize the flush only when no live write is waiting.
    budget.completed(MAX_RECORDS, SLICE + SLICE / 2, SLICE);
    assert_eq!(budget.rows(true), MAX_RECORDS * 3 / 4);
    assert_eq!(budget.rows(false), MAX_RECORDS);

    budget.completed(MAX_RECORDS, SLICE * 2, SLICE);
    assert!(budget.rows(false) > budget.rows(true));
    assert!(budget.rows(false) < MAX_RECORDS);

    // Slow commits still reduce quiet work even if preparing it was cheap.
    let mut budget = WriteBudget::new();
    budget.completed(MAX_RECORDS, SLICE * 2, SLICE * 2);
    assert_eq!(budget.rows(false), MAX_RECORDS * 3 / 4);
}

#[test]
fn a_shortened_import_commits_only_the_prefix_and_recovers_gaps_on_restart() {
    let files = Files::new();
    let mut history = files.open();
    history
        .import_budget
        .completed(MAX_RECORDS, SLICE * 4, Duration::ZERO);
    let limit = history.import_budget.rows(false);
    let prefix: String = (0..limit).map(record).collect();
    let invalid = record(limit).replace(":4000,", ":-1,");
    fs::write(
        &files.file,
        format!("{prefix}{invalid}{}", record(limit + 1)),
    )
    .unwrap();

    // Interrupt at a real commit. A slow reader may also hit the time limit first.
    let (_, id) = history.home.source(&files.file).unwrap();
    let key = history.keys.source(&id);
    while history.snapshot()[0].totals.is_none() {
        assert!(history.busy());
        history.step(now(), || false).unwrap();
    }
    let checkpoint = history
        .index
        .checkpoint(key, now().as_millisecond())
        .unwrap()
        .unwrap();
    let saved = history.snapshot()[0].totals.unwrap().tokens / 14_600;
    assert!((1..=limit as u64).contains(&saved));
    assert_eq!(checkpoint.state, ScanState::Reading);
    assert_eq!(checkpoint.offset, saved * record(0).len() as u64);
    drop(history);

    let snapshot = settle(&mut files.open());
    assert_eq!(snapshot.totals.unwrap().tokens, 14_600 * (limit as u64 + 1));
    assert_eq!(snapshot.gaps, [Gap::InvalidRecord]);
}

#[test]
fn interrupted_streams_deduplicate_before_and_after_resume() {
    for compressed in [false, true] {
        let files = Files::new();
        let content: String = (0..700).map(record).collect();
        if compressed {
            files.archive(&content);
        } else {
            fs::write(&files.file, &content).unwrap();
        }

        let mut history = files.open();
        while history.snapshot()[0].totals.is_none() {
            assert!(history.busy());
            history.step(now(), || false).unwrap();
        }
        let partial = history.snapshot()[0].totals.unwrap().tokens;
        assert!(partial > 0 && partial <= 14_600 * 256);
        drop(history);

        let final_result = settle(&mut files.open());
        assert_eq!(final_result.totals.unwrap().tokens, 14_600 * 700);
        assert!(final_result.gaps.is_empty());
    }
}

#[test]
fn positional_copies_cannot_claim_a_response_across_restart_and_replay() {
    let valid = record(1);
    let mut copy: serde_json::Value = serde_json::from_str(&valid).unwrap();
    copy["payload"]["usage"] = serde_json::json!([12000, 4000, 7000, 2600, 600, 14600]);
    let earlier = copy.to_string().replace("2026-12-27", "2026-12-26");
    let conflicting = copy.to_string().replace("gpt-6-sol", "gpt-6-luna");
    let prefix = format!("{earlier}\n{conflicting}\n{}", "\n".repeat(MAX_RECORDS));
    let input = format!("{prefix}{valid}");
    let expected = Totals {
        ordinary_input: 1_000,
        cache_reads: 4_000,
        cache_writes: 7_000,
        output: 2_600,
        reasoning: 600,
        tokens: 14_600,
        priced_tokens: 14_600,
        trillionths: Some(46_300_000_000),
    };

    for compressed in [false, true] {
        let files = Files::new();
        let path = if compressed {
            files.archive(&input)
        } else {
            fs::write(&files.file, &input).unwrap();
            files.file.clone()
        };

        // Stop after a real commit, before the first valid copy of the same response.
        let mut history = files.open();
        let (_, id) = history.home.source(&path).unwrap();
        let key = history.keys.source(&id);
        let checkpoint = (0..100)
            .find_map(|_| {
                history.step(now(), || false).unwrap();
                history
                    .index
                    .checkpoint(key, now().as_millisecond())
                    .unwrap()
            })
            .expect("no committed prefix");
        assert_eq!(checkpoint.state, ScanState::Reading);
        assert!((1..=prefix.len() as u64).contains(&checkpoint.offset));
        assert!(history.snapshot()[0].totals.is_none());
        drop(history);

        let mut history = files.open();
        let first = settle_at(&mut history, now());
        for summary in &first {
            assert_eq!(summary.totals, Some(expected));
            assert_eq!(summary.gaps, [Gap::InvalidRecord]);
        }

        if compressed {
            files.archive(&input.repeat(2));
        } else {
            files.append(&input);
        }
        history.reconcile();
        assert_eq!(settle_at(&mut history, now()), first);
        drop(history);
        assert_eq!(settle_at(&mut files.open(), now()), first);
    }
}

#[test]
fn revision_change_mid_query_replaces_all_periods_together() {
    let files = Files::new();
    let content: String = (0..600).map(record).collect();
    fs::write(&files.file, content).unwrap();
    assert_eq!(total(&mut files.open()).tokens, 600 * 14_600);

    let mut history = files.open();
    history.step(now(), || false).unwrap();
    assert_eq!(history.snapshot()[0].totals.unwrap().tokens, 256 * 14_600);

    let cutoff = "2026-12-27T06:00:00Z".parse().unwrap();
    history
        .set_calendar(cutoff, TimeZone::get("America/New_York").unwrap())
        .unwrap();
    assert!(history.snapshot()[0].totals.is_none());
    let [today, week, month] = settle_at(&mut history, cutoff);

    assert_eq!(today.totals.unwrap().tokens, 0);
    assert_eq!(week.totals.unwrap().tokens, 600 * 14_600);
    assert_eq!(month.totals.unwrap(), week.totals.unwrap());
}

#[test]
fn same_offset_in_a_new_generation_must_commit_the_first_batch() {
    let files = Files::new();
    let first: String = (0..256).map(record).collect();
    fs::write(&files.file, first).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 256 * 14_600);

    let replaced: String = (256..513).map(record).collect();
    fs::write(&files.file, replaced).unwrap();
    history.changed(&files.file);

    assert_eq!(total(&mut history).tokens, 513 * 14_600);
}

#[test]
fn a_new_live_file_interrupts_backfill_but_cannot_starve_it() {
    let files = Files::new();
    let old = files.home.join("archived_sessions");
    fs::create_dir(&old).unwrap();
    let content: String = (0..1600).map(record).collect();
    fs::write(old.join(NAME), content).unwrap();
    let mut history = files.open();
    while history.snapshot()[0].totals.is_none() {
        assert!(history.busy());
        history.step(now(), || false).unwrap();
    }
    let before = history.snapshot()[0].totals.unwrap().tokens;

    let small = record(2000)
        .replace(":12000,", ":12001,")
        .replace(":14600}", ":14601}");
    fs::write(&files.file, small).unwrap();
    history.changed(&files.file);
    for _ in 0..3 {
        history.step(now(), || false).unwrap();
    }
    let during = history.snapshot()[0].totals.unwrap().tokens;

    assert!(history.busy());
    assert!(during > before);
    assert_eq!(during % 14_600, 1);
    assert_eq!(total(&mut history).tokens, 1600 * 14_600 + 14_601);
}

#[test]
fn cancellation_during_a_slice_cannot_publish_or_commit_pending_facts() {
    use std::cell::Cell;

    let files = Files::new();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 0);

    let content: String = (0..500).map(record).collect();
    fs::write(&files.file, content).unwrap();
    history.changed(&files.file);
    history.step(now(), || false).unwrap();

    // Discovery is settled and the live reader is open. The first poll admits
    // this step and the second admits the first record. Cancel at the next
    // record or the pre-commit check, even if the time budget just expired.
    let polls = Cell::new(0);
    while polls.get() < 3 {
        assert!(history.busy());
        polls.set(0);
        history
            .step(now(), || {
                polls.set(polls.get() + 1);
                polls.get() >= 3
            })
            .unwrap();
    }

    assert!(history.snapshot()[0].totals.is_none());
    drop(history);
    let mut reopened = files.open();
    reopened.step(now(), || false).unwrap();
    assert!(reopened.snapshot()[0].totals.is_none());
    assert_eq!(total(&mut reopened).tokens, 500 * 14_600);
}

#[test]
fn fast_forward_holds_destructive_pruning_until_the_clock_is_rechecked() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 14_600);
    fs::remove_file(&files.file).unwrap();

    let forward = "2027-03-01T00:00:00Z".parse().unwrap();
    history.set_calendar(forward, TimeZone::UTC).unwrap();
    settle_at(&mut history, forward);

    history.set_calendar(now(), TimeZone::UTC).unwrap();
    assert_eq!(total(&mut history).tokens, 14_600);

    history.set_calendar(forward, TimeZone::UTC).unwrap();
    history.set_calendar(forward, TimeZone::UTC).unwrap();
    settle_at(&mut history, forward);
    history.set_calendar(now(), TimeZone::UTC).unwrap();
    assert_eq!(total(&mut history).tokens, 14_600);

    history.set_calendar(forward, TimeZone::UTC).unwrap();
    let checked = advance_hold(&mut history, forward);
    settle_at(&mut history, checked);
    history.set_calendar(now(), TimeZone::UTC).unwrap();
    assert_eq!(total(&mut history).tokens, 0);
}

#[test]
fn repeated_calendar_events_cannot_skip_or_extend_a_restart_hold() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    assert_eq!(total(&mut files.open()).tokens, 14_600);

    let jump = "2027-03-01T00:00:00Z".parse().unwrap();
    let mut history =
        History::open(&files.home, &files.database, [2; 32], jump, TimeZone::UTC).unwrap();
    let since = history.clock_check.as_ref().unwrap().since;
    for zone in [TimeZone::UTC, TimeZone::get("America/New_York").unwrap()] {
        history.set_calendar(jump, zone).unwrap();
        let held = settle_at(&mut history, jump);

        assert!(held.iter().all(|s| s.indexing && s.totals.is_none()));
        assert_eq!(history.clock_check.as_ref().unwrap().since, since);
        assert_eq!(history.index.last_observed, Some(now().as_millisecond()));
    }

    let checked = advance_hold(&mut history, jump);
    let settled = settle_at(&mut history, checked);

    assert_eq!(history.delay(checked), None);
    assert_eq!(history.index.last_observed, Some(checked.as_millisecond()));
    assert!(settled.iter().all(|s| !s.partial_history()));
}

#[test]
fn a_second_jump_restarts_the_wait_before_the_first_deadline() {
    let trusted = now().as_millisecond();
    let jump = trusted + RETENTION_MS;
    let changed = jump + 60_000;
    let hold = ClockHold::new(trusted, jump);

    let mut pending = ClockHold::observe(Some(hold), trusted, changed).unwrap();
    assert_eq!(pending.trusted_ms, trusted);
    assert_eq!(pending.candidate_ms, changed);

    pending.since = Instant::now() - CLOCK_RECHECK;
    let frozen = ClockHold::observe(Some(pending), trusted, changed).unwrap();
    assert!(!frozen.delay().is_zero());
}

#[test]
fn cutoff_is_exclusive_until_the_next_observation() {
    let files = Files::new();
    let exact = record(1).replace("01:00:00.001", "02:00:00.000");
    fs::write(&files.file, exact).unwrap();
    let mut history = files.open();

    assert_eq!(total(&mut history).tokens, 0);
    assert_eq!(history.delay(now()), Some(Duration::from_millis(1)));

    let later = "2026-12-27T02:00:00.001Z".parse().unwrap();
    assert_eq!(history.delay(later), Some(Duration::ZERO));
    history.step(later, || false).unwrap();
    let result = settle_at(&mut history, later);

    assert_eq!(result[0].totals.unwrap().tokens, 14_600);
    assert_eq!(history.delay(later), None);
}

#[test]
fn a_future_deadline_advances_only_the_new_interval_and_preserves_totals() {
    let files = Files::new();
    let mut input: String = (0..600).map(record).collect();
    input.push_str(&record(600).replace("01:00:00.001", "02:00:00.001"));
    input.push_str(&record(601).replace("01:00:00.001", "02:00:00.011"));
    fs::write(&files.file, input).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 600 * 14_600);
    assert_eq!(history.delay(now()), Some(Duration::from_millis(2)));
    drop(history);

    let mut restored = files.open();
    assert_eq!(total(&mut restored).tokens, 600 * 14_600);
    let first = "2026-12-27T02:00:00.002Z".parse().unwrap();
    restored.step(first, || false).unwrap();
    let snapshot = restored.snapshot();
    assert_eq!(snapshot[0].totals.unwrap().tokens, 601 * 14_600);
    settle_at(&mut restored, first);
    assert_eq!(restored.delay(first), Some(Duration::from_millis(10)));

    let second = "2026-12-27T02:00:00.012Z".parse().unwrap();
    restored.step(second, || false).unwrap();
    let result = settle_at(&mut restored, second);

    assert_eq!(restored.delay(second), None);
    for period in result {
        assert_eq!(period.totals.unwrap().tokens, 602 * 14_600);
        assert!(period.gaps.is_empty());
    }
}

#[test]
fn a_series_of_future_gaps_needs_only_one_wake_per_reason() {
    let files = Files::new();
    let mut records = record(0);
    for n in 1..=600 {
        let stamp = format!("02:00:00.{n:03}");
        records.push_str(
            &record(n)
                .replace("01:00:00.001", &stamp)
                .replace(":4000,", ":-1,"),
        );
    }
    fs::write(&files.file, records).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 14_600);
    assert_eq!(history.delay(now()), Some(Duration::from_millis(2)));

    let later = "2026-12-27T02:00:00.002Z".parse().unwrap();
    history.step(later, || false).unwrap();
    let [today, _, _] = history.snapshot();

    assert_eq!(today.gaps, [Gap::InvalidRecord]);
    assert_eq!(today.totals.unwrap().tokens, 14_600);
    assert_eq!(history.delay(later), None);
}

#[test]
fn repairing_an_unseen_gap_removes_its_deadline() {
    let files = Files::new();
    let invalid = record(1)
        .replace("01:00:00.001", "02:00:00.001")
        .replace(":4000,", ":-1,");
    fs::write(&files.file, invalid).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 0);
    assert_eq!(history.delay(now()), Some(Duration::from_millis(2)));

    fs::write(&files.file, record(1)).unwrap();
    history.changed(&files.file);
    let today = settle(&mut history);

    assert_eq!(today.totals.unwrap().tokens, 14_600);
    assert!(today.gaps.is_empty());
    assert_eq!(history.delay(now()), None);
}

#[test]
fn clock_jump_cannot_acknowledge_unseen_work_outside_a_false_retention_window() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 14_600);

    let forward = "2027-03-01T00:00:00Z".parse().unwrap();
    history.step(forward, || false).unwrap();
    history.set_calendar(forward, TimeZone::UTC).unwrap();
    files.append(&record(2));
    history.changed(&files.file);
    settle_at(&mut history, forward);
    fs::remove_file(&files.file).unwrap();

    history.set_calendar(now(), TimeZone::UTC).unwrap();
    assert_eq!(total(&mut history).tokens, 29_200);
    drop(history);

    let totals = total(&mut files.open());
    assert_eq!(totals.tokens, 29_200);
    assert_eq!(totals.trillionths, Some(92_600_000_000));
}

#[test]
fn local_periods_gain_gaps_when_the_exclusive_cutoff_passes_them() {
    let files = Files::new();
    let malformed = record(2)
        .replace("01:00:00.001", "02:00:00.000")
        .replace(":4000,", ":-1,");
    fs::write(&files.file, record(1) + &malformed).unwrap();
    let mut history = files.open();
    assert!(!settle(&mut history).partial_history());

    files.append(&record(3));
    history.changed(&files.file);
    let later = "2026-12-27T02:00:00.001Z".parse().unwrap();
    let [today, _, _] = settle_at(&mut history, later);

    assert_eq!(today.totals.unwrap().tokens, 29_200);
    assert_eq!(today.gaps, [Gap::InvalidRecord]);
}

#[test]
fn duplicate_time_becomes_relevant_after_the_cutoff_moves() {
    let files = Files::new();
    let older = record(1).replace("2026-12-27", "2026-12-26");
    let later_duplicate = record(1).replace("01:00:00.001", "02:00:00.000");
    fs::write(&files.file, older + &later_duplicate + &record(2)).unwrap();
    let mut history = files.open();
    assert!(!settle(&mut history).partial_history());

    files.append(&record(3));
    history.changed(&files.file);
    let later = "2026-12-27T02:00:00.001Z".parse().unwrap();
    let [today, week, _] = settle_at(&mut history, later);

    assert_eq!(today.totals.unwrap().tokens, 29_200);
    assert_eq!(week.totals.unwrap().tokens, 43_800);
    assert_eq!(today.gaps, [Gap::Attribution]);
}

#[test]
fn mixed_versions_preserve_earlier_legacy_only_coverage() {
    let files = Files::new();
    let legacy = SAMPLE
        .lines()
        .nth(3)
        .unwrap()
        .replace("2026-12-27", "2026-12-23");
    fs::write(&files.file, legacy + "\n").unwrap();
    let mut history = files.open();
    let [today, week, month] = settle_at(&mut history, now());
    assert!(today.gaps.is_empty());
    assert_eq!(week.gaps, [Gap::Legacy]);
    assert_eq!(month.gaps, [Gap::Legacy]);

    files.append(SAMPLE);
    history.changed(&files.file);
    let [today, week, month] = settle_at(&mut history, now());

    assert!(today.gaps.is_empty());
    assert_eq!(today.totals.unwrap().tokens, 14_600);
    assert_eq!(week.gaps, [Gap::Legacy]);
    assert_eq!(month.gaps, [Gap::Legacy]);
}

#[test]
fn expire_observations_even_if_the_history_directory_disappeared() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 14_600);

    fs::rename(files.home.join("sessions"), files.home.join("other")).unwrap();
    let forward = "2027-03-01T00:00:00Z".parse().unwrap();
    history.set_calendar(forward, TimeZone::UTC).unwrap();
    let checked = advance_hold(&mut history, forward);
    let [today, _, _] = settle_at(&mut history, checked);
    drop(history);

    assert_eq!(today.gaps, [Gap::Missing]);
    let db = rusqlite::Connection::open(&files.database).unwrap();
    let records: i64 = db
        .query_row("SELECT count(*) FROM fact", [], |r| r.get(0))
        .unwrap();
    assert_eq!(records, 0);
}

#[test]
fn unfinished_replacement_must_not_erase_prior_gaps() {
    let files = Files::new();
    let bad = record(1).replace(":4000,", ":-1,");
    fs::write(&files.file, bad).unwrap();
    let mut history = files.open();
    assert_eq!(settle(&mut history).gaps, [Gap::InvalidRecord]);

    let valid = record(2);
    fs::write(&files.file, &valid[..100]).unwrap();
    history.changed(&files.file);
    let partial = settle(&mut history);

    assert!(partial.gaps.contains(&Gap::PendingLine));
    assert!(partial.gaps.contains(&Gap::InvalidRecord));

    files.append(&valid[100..]);
    history.changed(&files.file);
    let complete = settle(&mut history);
    assert!(complete.gaps.is_empty());
    assert_eq!(complete.totals.unwrap().tokens, 14_600);
}

#[test]
fn foreign_inherited_payloads_with_incompatible_shapes_are_ignored() {
    let files = Files::new();
    let inherited = record(2)
        .replace("11111111-", "21111111-")
        .replace("\"output_tokens\":2600,", "");
    fs::write(&files.file, inherited + &record(1)).unwrap();

    let result = settle(&mut files.open());

    assert_eq!(result.totals.unwrap().tokens, 14_600);
    assert!(result.gaps.is_empty());
}

#[test]
fn equivalent_json_escapes_in_identifiers_deduplicate() {
    let files = Files::new();
    let escaped = record(1)
        .replace("PRIVATE_SENTINEL", "\\u0050RIVATE_SENTINEL")
        .replace("gpt-6-sol", "gpt-6-\\u0073ol");
    fs::write(&files.file, escaped + &record(1)).unwrap();

    let result = settle(&mut files.open());

    assert_eq!(result.totals.unwrap().tokens, 14_600);
    assert_eq!(result.totals.unwrap().trillionths, Some(46_300_000_000));
    assert!(result.gaps.is_empty());
}

#[test]
fn older_directories_reopen_pending_records_at_month_and_local_midnight() {
    let files = Files::new();
    let earlier = files.home.join("sessions/2025/03/15").join(NAME);
    fs::create_dir_all(earlier.parent().unwrap()).unwrap();
    let line = record(1).replace("2026-12-27T01:00:00.001Z", "2026-12-31T14:59:59.999Z");
    fs::write(&earlier, &line[..100]).unwrap();
    let zone = TimeZone::get("Asia/Tokyo").unwrap();
    let cutoff = "2026-12-31T15:00:00.000Z".parse().unwrap();
    let mut history = History::open(&files.home, &files.database, [2; 32], cutoff, zone).unwrap();
    let [today, _, _] = settle_at(&mut history, cutoff);
    assert_eq!(today.gaps, [Gap::PendingLine]);

    let mut stream = OpenOptions::new().append(true).open(&earlier).unwrap();
    stream.write_all(&line.as_bytes()[100..]).unwrap();
    drop(stream);
    history.changed(&earlier);
    let [today, week, month] = settle_at(&mut history, cutoff);

    assert!(today.gaps.is_empty());
    assert_eq!(today.totals.unwrap().tokens, 0);
    assert_eq!(week.totals.unwrap().tokens, 14_600);
    assert_eq!(month.totals.unwrap().tokens, 0);
}

#[test]
fn moving_a_bound_directory_cannot_reuse_an_old_scope() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    assert_eq!(total(&mut files.open()).tokens, 14_600);
    let moved = files.fixture.0.join("other");
    fs::rename(&files.home, &moved).unwrap();

    let result = History::open(&moved, &files.database, [2; 32], now(), TimeZone::UTC);

    assert!(matches!(result, Err(HistoryError::RebuildRequired)));
}

#[test]
fn reordered_duplicates_conflicts_and_broken_records_match_the_reference() {
    let mut rows = Vec::new();
    for id in 0..300 {
        rows.push(record(id));
        rows.push(record(id));
        if id % 3 == 0 {
            rows.push(record(id).replace("2026-12-27", "2026-12-26"));
        }
        if id % 5 == 0 {
            rows.push(record(id).replace("gpt-6-sol", "gpt-6.2-sol"));
        }
        if id % 7 == 0 {
            rows.push(record(id).replace(":4000,", ":null,"));
        }
    }

    for reverse in [false, true] {
        let files = Files::new();
        if reverse {
            rows.reverse();
            files.archive(&rows.concat());
        } else {
            fs::write(&files.file, rows.concat()).unwrap();
        }

        let [today, week, month] = settle_at(&mut files.open(), now());

        assert_eq!(today.totals.unwrap().tokens, 160 * 14_600);
        assert_eq!(week.totals.unwrap().tokens, 240 * 14_600);
        assert_eq!(week.totals.unwrap().trillionths, Some(240 * 46_300_000_000));
        assert_eq!(week.totals, month.totals);
        for snapshot in [today, week, month] {
            for gap in [Gap::InvalidRecord, Gap::Attribution, Gap::Conflict] {
                assert!(snapshot.gaps.contains(&gap));
            }
        }
        files.verify_private();
    }
}

#[test]
fn clocks_and_invalid_json_numbers_are_never_coerced() {
    let files = Files::new();
    let mut input = String::new();
    for (id, (original, invalid)) in [
        ("01:00:00.001", "01:00:60.001"),
        ("01:00:00.001", "24:00:00.001"),
        ("01:00:00.001", "01:60:00.001"),
        ("01:00:00.001Z", "01:00:00.001"),
        ("2026-12-27", "2026-02-29"),
        (":4000,", ":18446744073709551616,"),
        (":4000,", ":4000.0,"),
        (
            "\"total_tokens\":14600",
            "\"total_tokens\":14600,\"total_tokens\":14600",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        input.push_str(&record(id).replace(original, invalid));
    }
    fs::write(&files.file, input).unwrap();

    let [today, week, month] = settle_at(&mut files.open(), now());

    for snapshot in [today, week, month] {
        assert!(snapshot.gaps.contains(&Gap::InvalidRecord));
        assert!(snapshot.totals.is_none());
    }
}

#[test]
fn startup_during_false_clock_jump_keeps_newly_discovered_evidence() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    assert_eq!(total(&mut files.open()).tokens, 14_600);
    files.append(&record(2));

    let future = "2027-03-01T00:00:00Z".parse().unwrap();
    let mut history =
        History::open(&files.home, &files.database, [2; 32], future, TimeZone::UTC).unwrap();
    settle_at(&mut history, future);
    drop(history);

    assert_eq!(total(&mut files.open()).tokens, 29_200);
}

#[test]
fn live_hints_cannot_starve_requery_of_a_corrected_response() {
    let files = Files::new();
    fs::write(&files.file, record(1) + &record(2)).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 29_200);
    files.append(&record(2).replace("gpt-6-sol", "gpt-6.2-sol"));
    history.changed(&files.file);
    history.step(now(), || false).unwrap();
    history.step(now(), || false).unwrap();

    for id in 3..24 {
        files.append(&record(id));
        history.changed(&files.file);
        history.step(now(), || false).unwrap();
    }

    let current = &history.snapshot()[0];
    assert!(current.indexing);
    assert!(current.totals.is_some_and(|t| t.tokens > 14_600));
    let end = settle(&mut history);
    assert_eq!(end.totals.unwrap().tokens, 22 * 14_600);
    assert!(end.gaps.contains(&Gap::Conflict));
}

#[test]
fn all_ambiguous_dates_survive_an_additional_future_duplicate() {
    let files = Files::new();
    let yesterday = record(1).replace("2026-12-27", "2026-12-26");
    let tomorrow = record(1).replace("2026-12-27", "2026-12-28");
    fs::write(&files.file, yesterday + &record(1) + &tomorrow + &record(2)).unwrap();

    let [today, week, _] = settle_at(&mut files.open(), now());

    assert_eq!(today.totals.unwrap().tokens, 14_600);
    assert_eq!(week.totals.unwrap().tokens, 29_200);
    assert_eq!(today.gaps, [Gap::Attribution]);
}

#[test]
fn expired_duplicate_evidence_matches_a_fresh_reload() {
    let files = Files::new();
    let older = record(1).replace("2026-12-27", "2026-11-23");
    fs::write(&files.file, older + &record(1) + &record(2)).unwrap();
    let mut history = files.open();
    assert_eq!(settle(&mut history).gaps, [Gap::Attribution]);

    let later = "2026-12-29T02:00:00Z".parse().unwrap();
    history.set_calendar(later, TimeZone::UTC).unwrap();
    let observed = settle_at(&mut history, later);
    drop(history);
    let mut reopened =
        History::open(&files.home, &files.database, [2; 32], later, TimeZone::UTC).unwrap();

    assert_eq!(observed, settle_at(&mut reopened, later));
    assert_eq!(observed[0].totals.unwrap().tokens, 0);
    for period in &observed[1..] {
        assert_eq!(period.totals.unwrap().tokens, 29_200);
        assert!(period.gaps.is_empty());
    }
}

fn admit_small_file(history: &mut History, files: &Files) {
    let path = files
        .file
        .with_file_name(NAME.replace("01-00-00", "01-00-01"));
    let small = record(4097)
        .replace(":12000,", ":12001,")
        .replace(":14600}", ":14601}");
    fs::write(&path, small).unwrap();
    history.changed(&path);
    for _ in 0..5 {
        history.step(now(), || false).unwrap();
    }

    assert!(history.busy());
    assert_eq!(history.snapshot()[0].totals.unwrap().tokens % 14_600, 1);
}

#[test]
fn an_append_to_backfill_cannot_block_a_second_active_file() {
    let files = Files::new();
    let content: String = (0..4096).map(record).collect();
    fs::write(&files.file, content).unwrap();
    let mut history = files.open();
    while history.snapshot()[0].totals.is_none() {
        assert!(history.busy());
        history.step(now(), || false).unwrap();
    }

    files.append(&record(4096));
    history.changed(&files.file);
    admit_small_file(&mut history, &files);

    assert_eq!(total(&mut history).tokens, 4098 * 14_600 + 1);
    drop(history);
    assert_eq!(total(&mut files.open()).tokens, 4098 * 14_600 + 1);
}

#[test]
fn a_large_new_file_yields_to_the_next_live_notification() {
    let files = Files::new();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 0);
    let content: String = (0..4096).map(record).collect();
    fs::write(&files.file, content).unwrap();
    history.changed(&files.file);
    while history.snapshot()[0].totals.is_none_or(|t| t.tokens == 0) {
        assert!(history.busy());
        history.step(now(), || false).unwrap();
    }

    admit_small_file(&mut history, &files);

    assert_eq!(total(&mut history).tokens, 4097 * 14_600 + 1);
}

#[test]
fn two_long_reads_leave_room_for_a_third_file() {
    let files = Files::new();
    let content: String = (0..4096).map(record).collect();
    fs::write(&files.file, content).unwrap();
    let mut history = files.open();
    while history.snapshot()[0].totals.is_none() {
        assert!(history.busy());
        history.step(now(), || false).unwrap();
    }

    let second = files
        .file
        .with_file_name(NAME.replace("01-00-00", "01-00-02"));
    let content: String = (5000..9096).map(record).collect();
    fs::write(&second, content).unwrap();

    // Once selected, the live reader is no longer in the queue. It must
    // still use the shorter limit even before the third file arrives.
    history.import_budget = stalled_budget();
    let limit = history.import_budget.rows(true);
    let before = history.snapshot()[0].totals.unwrap().tokens;

    history.changed(&second);
    for _ in 0..2 {
        history.step(now(), || false).unwrap();
    }
    let added = history.snapshot()[0].totals.unwrap().tokens - before;
    assert!((1..=limit as u64 * 14_600).contains(&added));

    admit_small_file(&mut history, &files);

    assert_eq!(total(&mut history).tokens, 8193 * 14_600 + 1);
    drop(history);
    assert_eq!(total(&mut files.open()).tokens, 8193 * 14_600 + 1);
}

fn advance_hold(history: &mut History, wall: Timestamp) -> Timestamp {
    let elapsed = Duration::from_secs(10);
    history.clock_check.as_mut().unwrap().since = Instant::now() - elapsed;
    let recheck = Timestamp::from_millisecond(wall.as_millisecond() + 10_000).unwrap();
    assert_eq!(history.delay(recheck), Some(Duration::ZERO));
    history.step(recheck, || false).unwrap();
    recheck
}

#[test]
fn a_long_absence_rechecks_once_without_input_or_a_calendar_change() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    assert_eq!(total(&mut files.open()).tokens, 14_600);

    let open =
        |when| History::open(&files.home, &files.database, [2; 32], when, TimeZone::UTC).unwrap();
    let count = |sql| {
        rusqlite::Connection::open(&files.database)
            .unwrap()
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap()
    };

    for day in [40, 41, 42] {
        let when = Timestamp::from_millisecond(now().as_millisecond() + day * 86_400_000).unwrap();
        let mut history = open(when);
        let held = settle_at(&mut history, when);
        assert!(history.delay(when).is_some());
        assert!(held.iter().all(UsageSnapshot::partial_history));
        assert_eq!(count("SELECT count(*) FROM fact"), 1);
        if day < 42 {
            continue;
        }

        let later = advance_hold(&mut history, when);
        let settled = settle_at(&mut history, later);

        assert_eq!(history.delay(later), None);
        assert!(settled.iter().all(|period| !period.partial_history()));
        assert_eq!(count("SELECT count(*) FROM fact"), 0);
        assert_eq!(count("SELECT count(*) FROM source"), 1);
        assert_eq!(count("SELECT reconciled FROM meta"), later.as_millisecond());
        drop(history);
        let mut reopened = open(later);
        assert_eq!(settle_at(&mut reopened, later), settled);
        assert_eq!(reopened.delay(later), None);
    }
}

#[test]
fn an_unstable_clock_rearms_the_hold_and_keeps_old_evidence() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    assert_eq!(total(&mut files.open()).tokens, 14_600);
    fs::remove_file(&files.file).unwrap();

    let forward = "2027-03-01T00:00:00Z".parse().unwrap();
    let mut history = History::open(
        &files.home,
        &files.database,
        [2; 32],
        forward,
        TimeZone::UTC,
    )
    .unwrap();
    settle_at(&mut history, forward);

    let changed = "2027-03-01T00:10:00Z".parse().unwrap();
    let later = advance_hold(&mut history, changed);
    settle_at(&mut history, later);
    assert!(history.delay(later).is_some());

    history.set_calendar(now(), TimeZone::UTC).unwrap();
    assert_eq!(total(&mut history).tokens, 14_600);
    assert_eq!(history.delay(now()), None);
}

#[test]
fn replacing_an_expired_response_before_pruning_keeps_the_new_fact() {
    for archive in [false, true] {
        let files = Files::new();
        let expired: String = (0..600)
            .map(|n| {
                record(1)
                    .replace("2026-12-27", "2026-11-23")
                    .replace("01:00:00.001", &format!("01:00:00.{n:03}"))
            })
            .collect();
        if archive {
            files.archive(&expired);
        } else {
            fs::write(&files.file, &expired).unwrap();
        }

        let mut history = files.open();
        assert_eq!(total(&mut history).tokens, 0);
        let fresh = record(1)
            .replace("2026-12-27", "2026-12-29")
            .replace(":12000,", ":12001,")
            .replace(":14600}", ":14601}");
        if archive {
            files.archive(&fresh);
        } else {
            files.append(&fresh);
        }

        let later = "2026-12-29T02:00:00Z".parse().unwrap();
        history.set_calendar(later, TimeZone::UTC).unwrap();
        let observed = settle_at(&mut history, later);
        drop(history);

        for period in &observed {
            assert_eq!(period.totals.unwrap().tokens, 14_601);
            assert!(period.gaps.is_empty());
        }
        let db = rusqlite::Connection::open(&files.database).unwrap();
        let count: i64 = db
            .query_row("SELECT count(*) FROM alternate_time", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        drop(db);

        let mut reopened =
            History::open(&files.home, &files.database, [2; 32], later, TimeZone::UTC).unwrap();
        assert_eq!(settle_at(&mut reopened, later), observed);
        files.verify_private();
    }
}

#[test]
fn an_interrupted_source_purge_replays_a_returning_file_in_full() {
    for archive in [false, true] {
        let files = Files::new();
        let template = SAMPLE
            .lines()
            .nth(4)
            .unwrap()
            .replace("2026-12-27", "2027-02-01");
        let body: String = (0..600)
            .map(|n| {
                template.replace("resp_PRIVATE_SENTINEL", &format!("PRIVATE_SENTINEL_{n}")) + "\n"
            })
            .collect();
        let path = if archive {
            files.archive(&body)
        } else {
            fs::write(&files.file, body).unwrap();
            files.file.clone()
        };

        let mut history = files.open();
        assert_eq!(total(&mut history).tokens, 0);
        let hidden = files.fixture.0.join("moved");
        fs::rename(&path, &hidden).unwrap();

        let later = "2027-02-01T02:00:00Z".parse().unwrap();
        history.set_calendar(later, TimeZone::UTC).unwrap();
        let later = advance_hold(&mut history, later);
        let db = rusqlite::Connection::open(&files.database).unwrap();
        let count = || {
            db.query_row("SELECT count(*) FROM gap", [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(count(), 600);
        while count() == 600 {
            assert!(history.busy());
            history.step(later, || false).unwrap();
            assert!(history.snapshot()[0].partial_history());
        }
        assert!(count() > 0);
        drop(history);

        fs::rename(&hidden, &path).unwrap();
        let mut reopened =
            History::open(&files.home, &files.database, [2; 32], later, TimeZone::UTC).unwrap();
        let [today, _, _] = settle_at(&mut reopened, later);

        assert_eq!(count(), 600);
        assert!(today.totals.is_none());
        assert_eq!(today.gaps, [Gap::Unmatched]);
        files.verify_private();
    }
}

#[test]
fn an_interrupted_first_inventory_still_has_a_trusted_clock_on_restart() {
    let files = Files::new();
    fs::write(&files.file, record(1)).unwrap();
    let mut history = files.open();
    for _ in 0..50 {
        history.step(now(), || false).unwrap();
        if history.snapshot()[0]
            .totals
            .is_some_and(|t| t.tokens == 14_600)
        {
            break;
        }
    }
    assert!(history.busy());
    assert_eq!(history.snapshot()[0].totals.unwrap().tokens, 14_600);
    drop(history);

    let index = rusqlite::Connection::open(&files.database).unwrap();
    let reconciled: Option<i64> = index
        .query_row("SELECT reconciled FROM meta", [], |row| row.get(0))
        .unwrap();
    assert_eq!(reconciled, None);
    drop(index);

    fs::remove_file(&files.file).unwrap();
    let jump = "2027-03-01T00:00:00Z".parse().unwrap();
    let mut history =
        History::open(&files.home, &files.database, [2; 32], jump, TimeZone::UTC).unwrap();
    settle_at(&mut history, jump);

    assert!(history.delay(jump).is_some());
    history.set_calendar(now(), TimeZone::UTC).unwrap();
    assert_eq!(total(&mut history).tokens, 14_600);
}

#[test]
fn continuous_notifications_do_not_block_retention_after_inventory() {
    let files = Files::new();
    let content: String = (0..MAX_RECORDS).map(record).collect();
    fs::write(&files.file, content).unwrap();
    let mut history = files.open();
    assert_eq!(total(&mut history).tokens, 14_600 * MAX_RECORDS as u64);

    let later = "2027-03-01T00:00:00Z".parse().unwrap();
    history.set_calendar(later, TimeZone::UTC).unwrap();
    let later = advance_hold(&mut history, later);
    history.prune_budget = stalled_budget();
    let index = rusqlite::Connection::open(&files.database).unwrap();
    let count = |sql| {
        index
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let mut first_page = None;
    for _ in 0..40 {
        history.changed(&files.file);
        history.step(later, || false).unwrap();
        if first_page.is_none() {
            let removed = MAX_RECORDS as i64 - count("SELECT count(*) FROM fact");
            if removed > 0 {
                first_page = Some(removed);
            }
        }
    }

    assert_eq!(first_page, Some(MAX_RECORDS as i64 / 4));
    assert_eq!(count("SELECT count(*) FROM fact"), 0);
    assert_eq!(count("SELECT count(*) FROM source"), 1);
    assert_eq!(count("SELECT reconciled FROM meta"), later.as_millisecond());
    drop(index);

    settle_at(&mut history, later);
    assert_eq!(history.delay(later), None);
}

//! Resume a real append after the writer fails, without consuming its journal in the probe.

use std::io::Write;
use std::path::Path;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rusqlite::{Connection, OpenFlags};

use super::*;
use crate::domain::period::Period;
use crate::domain::usage::{Gap, Totals};
use crate::history_fixture::Fixture;
use crate::runtime::local::History;
use crate::usage::reader::MAX_RECORDS;

const APPENDED_FACTS: usize = 64;
const FILE: &str = "WINPROMPT_TEST_APPEND_FILE";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    BeforeCommit = 51,
    AfterCommit = 52,
    Full = 53,
}

fn fail_append(fault: Fault, file: PathBuf) -> ! {
    let root = Fixture::child_root();
    let (directory, home) = history_profile(&root);
    let saved = load(&directory).unwrap();
    assert_eq!(
        saved.history,
        Some(sources::history_folder(&home).unwrap().scope)
    );
    assert!(!saved.history_paused && saved.account.is_none());
    let mut history = History::open(
        &home,
        &directory.database().unwrap(),
        directory.index_key().unwrap(),
        Timestamp::now(),
        TimeZone::UTC,
    )
    .unwrap();

    history.with_append(file, APPENDED_FACTS, |index, update| {
        assert_eq!(update.batch.facts.len(), APPENDED_FACTS);
        assert_eq!(update.batch.issues.len(), 1);
        fs::write(
            root.join("attempted-offset"),
            update.next.offset.to_string(),
        )
        .unwrap();
        match fault {
            Fault::BeforeCommit | Fault::AfterCommit => {
                index.exit_at_commit(update, fault == Fault::BeforeCommit)
            }
            Fault::Full => {
                index.prevent_growth();
                let result = index.commit(update, &|| false);
                assert!(matches!(result, Err(HistoryError::DiskFull)));
            }
        }
    });
    drop(history);
    std::process::exit(Fault::Full as i32);
}

fn import(directory: &Directory, home: &Path) -> (Totals, Vec<Gap>) {
    let mut state = AppState::default();
    let mut workers = local_worker(directory.clone(), home);
    until(&mut state, &mut workers, |s| {
        s.history.problem.is_some()
            || s.history
                .latest
                .as_ref()
                .is_some_and(|o| !o.summaries[0].indexing)
    });
    stop(workers);

    assert_eq!(state.history.problem, None);
    assert!(state.history.residual.is_none());
    assert_eq!(state.prefs, load(directory).unwrap());
    assert!(state.prefs.account.is_none());
    let summaries = state.history.latest.unwrap().summaries;
    // Keep midnight from moving the fixture out of the selected period.
    let week = &summaries[Period::SevenDays.index()];
    (week.totals.unwrap(), week.gaps.clone())
}

fn check_index(path: &Path, length: usize, offset: usize, state: &str, facts: usize, days: usize) {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    let integrity: String = db
        .query_one("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    assert!(
        !db.prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );

    let source: (usize, usize, String, usize) = db
        .query_one(
            "SELECT byte_length,committed,state,generation FROM source",
            [],
            |r| r.try_into(),
        )
        .unwrap();
    assert_eq!(source, (length, offset, state.into(), 1));
    let counts: (usize, usize) = db
        .query_one(
            "SELECT count(*),sum(input=12000 AND reads=4000 AND writes=7000
             AND output=2600 AND reasoning=600 AND total=14600
             AND conflict=0 AND attribution=0) FROM fact",
            [],
            |r| r.try_into(),
        )
        .unwrap();
    assert_eq!(counts, (facts, facts));
    // Each observed UTC day contributes one occurrence of the same undated gap.
    let coverage: (String, usize, usize, usize) = db
        .query_one(
            "SELECT reason,occurrences,generation,(SELECT count(*) FROM source_day) FROM gap",
            [],
            |r| r.try_into(),
        )
        .unwrap();
    assert_eq!(coverage, ("invalid".into(), days, 1, days));
}

fn interrupt(fault: Fault, root: &Path, file: &Path) -> usize {
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .current_dir(root)
        .env(FILE, file)
        .args(["--exact", thread::current().name().unwrap()])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(fault as i32), "{run:?}");
    fs::read_to_string(root.join("attempted-offset"))
        .unwrap()
        .parse()
        .unwrap()
}

// Only blank lines can vary across reader yields. Leave a duplicate and a new
// response beyond the attempted cursor so even a committed batch needs a retry.
fn append_records(file: &Path, when: Timestamp, first: &str) -> (String, usize) {
    let mut append = String::from("invalid\n");
    append.extend((1..=APPENDED_FACTS).map(|id| record_at(id, when)));
    let padding = append.len();
    append.push_str(&"\n".repeat(MAX_RECORDS));
    append.push_str(first);
    append.push_str(&record_at(APPENDED_FACTS + 1, when));
    fs::OpenOptions::new()
        .append(true)
        .open(file)
        .unwrap()
        .write_all(append.as_bytes())
        .unwrap();
    (append, padding)
}

fn check_restart(fault: Fault) {
    if let Some(file) = std::env::var_os(FILE) {
        fail_append(fault, file.into());
    }

    with_history(|directory, home, file| {
        let when = Timestamp::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap();
        let yesterday = when.checked_sub(Duration::from_secs(86_400)).unwrap();
        let first = record_at(0, yesterday);
        let prefix = format!("{first}invalid\n");
        fs::write(&file, &prefix).unwrap();
        let prefs = Preferences {
            history: Some(sources::history_folder(&home).unwrap().scope),
            ..Default::default()
        };
        assert!(save(&directory, &prefs));
        assert_eq!(import(&directory, &home).0.tokens, 14_600);

        let db = directory.database().unwrap();
        let archive = db.with_extension("sqlite3.invalid");
        Connection::open(&archive)
            .unwrap()
            .execute_batch("PRAGMA user_version=9")
            .unwrap();
        drop(directory);

        let (append, padding) = append_records(&file, when, &first);
        let length = prefix.len() + append.len();
        let root = home.parent().unwrap();
        let protected = [
            &file,
            &db.with_file_name("index.key"),
            &archive,
            &db.with_file_name("settings.json"),
        ];
        let original = protected.map(|path| fs::read(path).unwrap());
        assert!(original[0] == format!("{prefix}{append}").as_bytes());
        let seed = fs::read(&db).unwrap();

        let attempted = interrupt(fault, root, &file);
        let start = prefix.len() + padding;
        assert!((start..=start + MAX_RECORDS).contains(&attempted));
        assert!(protected.map(|path| fs::read(path).unwrap()) == original);

        // Recover a copy first. The consented worker must handle the original hot journal.
        let probe = root.join("probe.sqlite3");
        fs::copy(&db, &probe).unwrap();
        let journal = db.with_extension("sqlite3-journal");
        assert_eq!(journal.exists(), fault == Fault::BeforeCommit);
        if fault == Fault::BeforeCommit {
            assert!(
                fs::read(&db).unwrap() != seed,
                "no dirty pages reached disk"
            );
            fs::copy(&journal, probe.with_extension("sqlite3-journal")).unwrap();
        }
        if fault == Fault::AfterCommit {
            check_index(&probe, length, attempted, "reading", APPENDED_FACTS + 1, 2);
        } else {
            check_index(&probe, prefix.len(), prefix.len(), "complete", 1, 1);
        }

        let (directory, _) = history_profile(root);
        let resumed = import(&directory, &home);
        assert_eq!(load(&directory).unwrap(), prefs);
        assert!(!journal.exists());
        check_index(&db, length, length, "complete", APPENDED_FACTS + 2, 2);

        let clean = Instance::at(&root.join("clean"))
            .unwrap()
            .unwrap()
            .directory();
        assert!(save(&clean, &prefs));
        assert_eq!(resumed, import(&clean, &home));
        assert_eq!(resumed.0.tokens, (APPENDED_FACTS + 2) as u64 * 14_600);
        assert_eq!(resumed.1, [Gap::InvalidRecord]);
        assert!(protected.map(|path| fs::read(path).unwrap()) == original);
    });
}

#[test]
fn worker_resumes_after_sqlite_full() {
    check_restart(Fault::Full);
}

#[test]
fn worker_resumes_when_writer_exits_before_commit() {
    check_restart(Fault::BeforeCommit);
}

#[test]
fn worker_resumes_when_writer_exits_after_commit() {
    check_restart(Fault::AfterCommit);
}

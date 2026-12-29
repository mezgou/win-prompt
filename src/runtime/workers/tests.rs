use std::fs;
use std::mem::DropGuard;
use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::app::preferences::{Problem, Registration};
use crate::app::{AppState, Command};
use crate::platform::local::Instance;

pub(super) fn no_startup(action: StartupAction) -> StartupResult {
    assert_eq!(action, StartupAction::Check);
    StartupResult::Observed(Registration::Absent)
}

impl Workers {
    pub(in crate::runtime) fn isolated(directory: &Directory) -> Workers {
        Workers::with_location(directory.clone(), no_startup, || {
            panic!("settings and private index work cannot resolve a Codex home")
        })
        .unwrap()
    }
}

fn round_trip(state: &mut AppState, workers: &mut Workers) {
    let start = Instant::now();
    loop {
        for event in workers.drain() {
            state.update(event, &[]);
        }
        if state.settled() {
            break;
        }
        if let Some(command) = state.pending()
            && let Some(accepted) = workers.submit(command)
        {
            state.update(accepted, &[]);
        }
        assert!(start.elapsed() < Duration::from_secs(5), "worker stalled");
        thread::sleep(Duration::from_millis(1));
    }
}

fn stop(mut workers: Workers) {
    let start = Instant::now();
    while !workers.shutdown() {
        assert!(workers.drain().is_empty());
        assert!(start.elapsed() < Duration::from_secs(5), "shutdown stalled");
        thread::sleep(Duration::from_millis(1));
    }
}

fn fixture(name: &str, case: impl FnOnce(Directory)) {
    let base = std::env::temp_dir();
    let path = base.join(format!("WinPrompt-worker-{name}-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let path = DropGuard::new(path, |path| {
        assert_eq!(path.parent(), Some(base.as_path()));
        fs::remove_dir_all(path).unwrap();
    });
    let directory = Instance::at(&path.join("private"))
        .unwrap()
        .unwrap()
        .directory();
    case(directory);
}

#[test]
fn late_source_failures_cannot_queue_writes_after_the_worker_closes() {
    fixture("late-replies", |directory| {
        let prefs = Preferences {
            account: Some(Binding {
                home: [1; 32],
                cli: [2; 32],
            }),
            history: Some([3; 32]),
            ..Default::default()
        };
        assert!(save(&directory, &prefs));
        let mut workers = Workers::with_startup(directory.clone(), no_startup).unwrap();
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        let request = state.connection.account.due(state.clock.now).unwrap();
        state.update(Event::Started(request), &[]);
        let ticket = state.history.plan().unwrap().ticket;

        state.update(Event::Command(Command::Exit), &[]);
        assert!(workers.drain().is_empty());
        assert!(state.settled());

        // A terminal result can land between the last drain and closing the
        // command mailbox. Queue both replies in that exact interval.
        assert!(
            workers
                .out
                .complete(Reply::Account(request, Err(Failure::HomeChanged).into()))
        );
        assert!(
            workers
                .out
                .complete(Reply::HistoryFailed(ticket, HistoryError::ScopeChanged))
        );
        assert!(!workers.shutdown());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for event in workers.drain() {
                state.update(event, &[]);
            }
            if workers.shutdown() {
                break;
            }
            let wait = deadline
                .checked_duration_since(Instant::now())
                .expect("worker stalled");
            workers.signal().wait(None, None, Some(wait)).unwrap();
        }

        assert!(state.settled(), "save requested after shutdown");
        assert_eq!(state.prefs, prefs);
        assert_eq!(load(&directory).unwrap(), prefs);
        assert!(state.connection.account.active().is_none());
        assert!(state.history.plan().is_none());
    });
}

#[test]
fn preference_worker_saves_actual_startup_and_placement_then_reopens_without_enabling() {
    fixture("save", |directory| {
        let mut state = AppState::default();
        let mut worker = Workers::with_startup(directory.clone(), |action| match action {
            StartupAction::Check => StartupResult::Observed(Registration::Absent),
            StartupAction::Enable => StartupResult::Applied(Registration::Enabled),
            StartupAction::Disable => panic!("unexpected removal"),
        })
        .unwrap();
        round_trip(&mut state, &mut worker);
        assert!(directory.read_settings().unwrap().is_none());

        state.update(Event::Command(Command::TrayOnly), &[]);
        state.update(Event::Command(Command::Lock), &[]);
        state.update(Event::Command(Command::Startup(StartupAction::Enable)), &[]);
        round_trip(&mut state, &mut worker);
        stop(worker);

        let expected = state.prefs;
        assert!(expected.startup && expected.locked && expected.tray_only);
        let mut next = AppState::default();
        let mut worker = Workers::with_startup(directory, no_startup).unwrap();
        round_trip(&mut next, &mut worker);

        assert_eq!(next.prefs, expected);
        assert_eq!(next.persistence.registration, Registration::Absent);
        stop(worker);
    });
}

#[test]
fn explicit_recovery_replaces_only_the_damaged_settings() {
    fixture("recover", |directory| {
        let original = br#"{"version":50,"new-data":"fixture-sentinel"}"#;
        directory.write_settings(original).unwrap();
        let mut worker = Workers::with_startup(directory.clone(), no_startup).unwrap();
        let mut state = AppState::default();
        round_trip(&mut state, &mut worker);

        state.update(Event::Command(Command::TrayOnly), &[]);
        round_trip(&mut state, &mut worker);
        assert_eq!(directory.read_settings().unwrap().unwrap(), original);
        assert_eq!(
            state.persistence.problem,
            Some(Problem::Read(ReadError::Newer))
        );

        state.update(Event::Command(Command::RecoverPreferences), &[]);
        round_trip(&mut state, &mut worker);
        assert_eq!(load(&directory).unwrap(), Preferences::default());
        assert!(state.persistence.problem.is_none());
        stop(worker);
    });
}

#[test]
fn a_panicking_worker_closes_its_mailbox_and_reports_failure() {
    fixture("panic", |directory| {
        let mut worker =
            Workers::with_startup(directory, |_| panic!("synthetic worker fault")).unwrap();
        let mut state = AppState::default();
        round_trip(&mut state, &mut worker);

        assert_eq!(state.persistence.problem, Some(Problem::Worker));
        assert!(worker.shutdown());
    });
}

fn cycle(state: &mut AppState, workers: &mut Workers) {
    use crate::app::connection::Clock;
    use crate::app::schedule::Now;

    let clock = Clock {
        now: Now {
            unix: jiff::Timestamp::now().as_second(),
            elapsed: Duration::ZERO,
        },
        ..Default::default()
    };
    state.update_at(Event::Tick, &[], clock);
    for event in workers.drain() {
        state.update(event, &[]);
    }
    workers.history(state.history.plan());
    if let Some(operation) = state.pending()
        && let Some(event) = workers.submit(operation)
    {
        state.update(event, &[]);
    }
}

fn until(state: &mut AppState, workers: &mut Workers, ready: impl Fn(&AppState) -> bool) {
    let start = Instant::now();
    loop {
        cycle(state, workers);
        if ready(state) {
            break;
        }
        let remaining = Duration::from_secs(8)
            .checked_sub(start.elapsed())
            .expect("lost worker or watch notification");
        workers.signal().wait(None, None, Some(remaining)).unwrap();
    }
}

fn total(state: &AppState) -> Option<u64> {
    let last = state.history.latest.as_ref()?;
    let day = &last.summaries[0];
    if day.indexing {
        return None;
    }
    Some(day.totals?.tokens)
}

fn record(number: usize) -> String {
    record_at(number, jiff::Timestamp::now())
}

fn record_at(number: usize, when: jiff::Timestamp) -> String {
    let original = include_str!("../../../tests/fixtures/rollout-0.180.0.jsonl");
    let row = original
        .lines()
        .next()
        .unwrap()
        .replace("2026-12-27T01:00:00.001Z", &when.to_string())
        .replace(
            "resp_PRIVATE_SENTINEL",
            &format!("PRIVATE_SENTINEL_{number}"),
        );
    format!("{row}\n")
}

fn history_profile(root: &Path) -> (Directory, PathBuf) {
    let base = Path::new(root.to_str().unwrap().trim_start_matches(r"\\?\"));
    let data = base.join("private");
    let directory = Instance::at(&data).unwrap().unwrap().directory();
    (directory, base.join("home-PRIVATE_SENTINEL"))
}

fn with_history<T>(case: impl FnOnce(Directory, PathBuf, PathBuf) -> T) -> T {
    use crate::history_fixture::Fixture;

    let temp = Fixture::new();
    let (directory, home) = history_profile(&temp.0);
    let time = jiff::tz::TimeZone::UTC.to_datetime(jiff::Timestamp::now());
    let rel = time
        .strftime("sessions/%Y/%m/%d/rollout-%Y-%m-%dT%H-%M-%S")
        .to_string();
    let file = home.join(format!("{rel}-11111111-0000-7000-a000-123456789abc.jsonl"));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    case(directory, home, file)
}

fn local_worker(directory: Directory, home: &Path) -> Workers {
    let home = home.to_path_buf();
    Workers::with_location(directory, no_startup, move || Ok(home.clone())).unwrap()
}

impl Workers {
    /// Exercise the regular history worker without consulting the user's profile or startup key.
    pub(in crate::runtime) fn with_import<T>(rows: usize, run: impl FnOnce(Self, u64) -> T) -> T {
        use std::io::{BufWriter, Write};

        with_history(|directory, home, file| {
            let now = jiff::Timestamp::from_second(jiff::Timestamp::now().as_second()).unwrap();
            let mut writer = BufWriter::new(fs::File::create_new(file).unwrap());
            for n in 0..rows {
                writer.write_all(record_at(n, now).as_bytes()).unwrap();
            }
            let bytes = writer.into_inner().unwrap().metadata().unwrap().len();
            let mut prefs = Preferences {
                history: Some(sources::history_folder(&home).unwrap().scope),
                tray_only: true,
                ..Default::default()
            };
            prefs.anchor.bottom = false;
            assert!(save(&directory, &prefs));
            run(local_worker(directory, &home), bytes)
        })
    }
}

#[test]
fn folder_review_and_scanning_agree_on_windows_path_spelling() {
    with_history(|directory, home, file| {
        fs::write(&file, record(1)).unwrap();
        let alias = format!("{}/", home.to_str().unwrap().replace('\\', "/"));
        let mut workers = local_worker(directory, Path::new(&alias));
        let mut state = AppState::default();
        allow(&mut state, &mut workers);
        until(&mut state, &mut workers, |s| {
            total(s).is_some() || s.prefs.history_paused
        });
        stop(workers);

        assert_eq!(total(&state), Some(14_600));
        let folder = sources::history_folder(Path::new(&alias)).unwrap();
        assert_eq!(folder.path, home.to_str().unwrap());
        assert_eq!(Some(folder.scope), state.prefs.history);
    });
}

#[test]
fn refresh_rechecks_the_selected_folder_even_if_the_old_one_still_exists() {
    with_history(|directory, home, file| {
        fs::write(&file, record(1)).unwrap();
        let changed = Arc::new(AtomicBool::new(false));
        let switch = Arc::clone(&changed);
        let other = home.with_file_name("other");
        fs::create_dir(&other).unwrap();
        let mut workers = Workers::with_location(directory.clone(), no_startup, move || {
            Ok(if switch.load(Ordering::Acquire) {
                other.clone()
            } else {
                home.clone()
            })
        })
        .unwrap();
        let mut state = AppState::default();
        allow(&mut state, &mut workers);
        until(&mut state, &mut workers, |s| total(s) == Some(14_600));

        changed.store(true, Ordering::Release);
        state.update(Event::Command(Command::Refresh), &[]);
        until(&mut state, &mut workers, |s| {
            s.prefs.history_paused && s.settled()
        });
        stop(workers);

        assert!(file.exists() && directory.database().unwrap().exists());
        assert!(state.history.latest.is_none());
        assert!(load(&directory).unwrap().history_paused);
    });
}

#[test]
fn manual_refresh_recovers_an_unlocked_archive_without_new_consent() {
    use crate::domain::usage::Gap;

    with_history(|directory, home, file| {
        let archive = file.with_extension("jsonl.zst");
        let bytes = zstd::stream::encode_all(record(1).as_bytes(), 1).unwrap();
        fs::write(&archive, &bytes).unwrap();
        let lease = fs::File::open(&archive).unwrap();
        lease.try_lock().unwrap();
        let mut state = AppState::default();
        let mut workers = local_worker(directory.clone(), &home);
        allow(&mut state, &mut workers);
        until(&mut state, &mut workers, |s| {
            s.history
                .latest
                .as_ref()
                .is_some_and(|o| !o.summaries[0].indexing)
        });
        let blocked = &state.history.latest.as_ref().unwrap().summaries[0];
        assert_eq!(blocked.gaps, [Gap::Unreadable]);
        assert!(blocked.totals.is_none());
        let consent = state.prefs.history;

        lease.unlock().unwrap();
        state.update(Event::Command(Command::Refresh), &[]);
        until(&mut state, &mut workers, |s| total(s) == Some(14_600));
        stop(workers);

        for summary in state.history.latest.as_ref().unwrap().summaries.iter() {
            assert!(summary.gaps.is_empty());
            assert_eq!(summary.totals.unwrap().tokens, 14_600);
        }
        assert!(consent.is_some());
        assert_eq!(load(&directory).unwrap().history, consent);
        assert!(fs::read(archive).unwrap() == bytes);
    });
}

#[test]
fn a_changed_destination_never_discards_the_previous_index() {
    use std::sync::Mutex;

    with_history(|directory, home, file| {
        let db = directory.database().unwrap();
        let key = db.with_file_name("index.key");
        let (state, workers) = indexed_worker(&directory, &home, &file);
        let old_scope = state.prefs.history;
        stop(workers);
        let initial = (fs::read(&db).unwrap(), fs::read(&key).unwrap());

        let next = home.with_file_name("replacement");
        fs::create_dir(&next).unwrap();
        let current = Arc::new(Mutex::new(next));
        let location = Arc::clone(&current);
        let mut workers = Workers::with_location(directory.clone(), no_startup, move || {
            Ok(location.lock().unwrap().clone())
        })
        .unwrap();
        let mut state = AppState::default();
        until(&mut state, &mut workers, |s| {
            s.prefs.history_paused && s.settled()
        });
        state.update(Event::Command(Command::EnableHistory), &[]);
        until(&mut state, &mut workers, AppState::settled);
        assert!(matches!(state.history.preview, Some(Ok(_))));

        state.update(Event::Command(Command::GrantHistory), &[]);
        *current.lock().unwrap() = home.clone();
        until(&mut state, &mut workers, AppState::settled);
        stop(workers);

        let saved = load(&directory).unwrap();
        assert_eq!(saved.history, old_scope);
        assert!(saved.history_paused && !saved.pending_cleanup);
        assert_eq!((fs::read(&db).unwrap(), fs::read(&key).unwrap()), initial);
        assert!(state.history.latest.is_none());
        assert!(state.may_enable_history());

        let mut workers = local_worker(directory, &home);
        let mut restarted = AppState::default();
        until(&mut restarted, &mut workers, AppState::settled);
        stop(workers);
        assert_eq!(restarted.prefs, saved);
        assert!(db.exists() && key.exists());
    });
}

fn allow(state: &mut AppState, workers: &mut Workers) {
    until(state, workers, AppState::settled);
    state.update(Event::Command(Command::EnableHistory), &[]);
    until(state, workers, AppState::settled);
    assert!(matches!(state.history.preview, Some(Ok(_))));
    state.update(Event::Command(Command::GrantHistory), &[]);
    until(state, workers, AppState::settled);
    assert!(state.prefs.account.is_none());
}

fn indexed_worker(directory: &Directory, home: &Path, file: &Path) -> (AppState, Workers) {
    fs::write(file, record(1)).unwrap();
    let mut state = AppState::default();
    let mut workers = local_worker(directory.clone(), home);
    allow(&mut state, &mut workers);
    until(&mut state, &mut workers, |s| total(s) == Some(14_600));

    (state, workers)
}

#[test]
fn live_notification_reaches_the_ui_and_durable_revocation_removes_only_private_usage() {
    use std::io::Write;

    with_history(|directory, home, file| {
        let data = directory
            .database()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let db = data.join("usage.sqlite3");
        let key = data.join("index.key");
        let first = record(1);
        fs::write(&file, &first).unwrap();
        let mut state = AppState::default();
        let mut workers = local_worker(directory.clone(), &home);
        until(&mut state, &mut workers, AppState::settled);
        assert!(!db.exists() && !key.exists());

        allow(&mut state, &mut workers);
        until(&mut state, &mut workers, |s| total(s) == Some(14_600));
        assert!(db.exists() && key.exists());
        assert!(state.history.latest.as_ref().unwrap().watching);

        let second = record(2);
        let start = Instant::now();
        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(second.as_bytes())
            .unwrap();
        until(&mut state, &mut workers, |s| total(s) == Some(29_200));
        println!("Append to UI snapshot in {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_secs(2));

        workers.history(None);
        stop(workers);
        let mut state = AppState::default();
        let mut workers = local_worker(directory.clone(), &home);
        until(&mut state, &mut workers, |s| total(s) == Some(29_200));
        state.update(Event::Command(Command::DisableHistory), &[]);
        state.update(Event::Command(Command::ConfirmRemoval), &[]);
        until(&mut state, &mut workers, AppState::settled);
        assert!(!state.history.cleanup_failed);
        assert!(!db.exists() && !key.exists());
        assert!(!load(&directory).unwrap().pending_cleanup);
        assert_eq!(fs::read_to_string(&file).unwrap(), first + &second);
        stop(workers);
    });
}

#[test]
fn revoking_during_backfill_preempts_import_and_discards_late_progress() {
    use std::io::Write;

    with_history(|directory, home, file| {
        let mut rows = std::io::BufWriter::new(fs::File::create(&file).unwrap());
        for i in 0..5000 {
            rows.write_all(record(i).as_bytes()).unwrap();
        }
        rows.flush().unwrap();
        drop(rows);

        let mut state = AppState::default();
        let mut workers = local_worker(directory.clone(), &home);
        allow(&mut state, &mut workers);
        until(&mut state, &mut workers, |s| s.history.latest.is_some());
        assert!(state.history.latest.as_ref().unwrap().summaries[0].indexing);
        state.update(Event::Command(Command::DisableHistory), &[]);
        state.update(Event::Command(Command::ConfirmRemoval), &[]);
        until(&mut state, &mut workers, AppState::settled);
        assert!(state.history.latest.is_none());
        assert!(!directory.database().unwrap().exists());
        assert!(file.is_file());
        assert!(load(&directory).unwrap().history.is_none());
        stop(workers);
    });
}

#[test]
fn corruption_is_isolated_until_explicit_rebuild_then_newer_data_is_preserved() {
    use crate::domain::usage::HistoryError;

    with_history(|directory, home, file| {
        let path = directory.database().unwrap();
        let isolated = path.with_extension("sqlite3.invalid");
        let (_, worker) = indexed_worker(&directory, &home, &file);
        stop(worker);

        fs::write(&path, b"synthetic-damaged-file").unwrap();
        let mut state = AppState::default();
        let mut worker = local_worker(directory.clone(), &home);
        until(&mut state, &mut worker, |s| s.history.problem.is_some());

        assert_eq!(state.history.problem, Some(HistoryError::RebuildRequired));
        assert_eq!(fs::read(&isolated).unwrap(), b"synthetic-damaged-file");
        assert!(!path.exists());
        assert!(directory.database().is_err());
        assert!(state.history.latest.is_none());
        allow(&mut state, &mut worker);
        until(&mut state, &mut worker, |s| total(s) == Some(14_600));
        assert!(!isolated.exists());
        stop(worker);

        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA user_version=999").unwrap();
        drop(db);
        let before = fs::read(&path).unwrap();
        let mut state = AppState::default();
        let mut worker = local_worker(directory, &home);
        until(&mut state, &mut worker, |s| s.history.problem.is_some());

        assert_eq!(state.history.problem, Some(HistoryError::NewerIndex));
        assert!(!state.may_enable_history());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!isolated.exists());
        stop(worker);
    });
}

#[test]
fn obsolete_decoder_keeps_consent_but_requires_an_explicit_rebuild() {
    use crate::domain::usage::HistoryError;

    with_history(|directory, home, file| {
        let path = directory.database().unwrap();
        let isolated = path.with_extension("sqlite3.invalid");
        let key = path.with_file_name("index.key");
        let available = record(1);
        fs::write(&file, format!("{available}{}", record(2))).unwrap();
        let mut state = AppState::default();
        let mut worker = local_worker(directory.clone(), &home);
        allow(&mut state, &mut worker);
        until(&mut state, &mut worker, |s| total(s) == Some(29_200));
        stop(worker);

        // Model a decoder-2 index with one observation no longer in the trusted source.
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute("UPDATE meta SET decoder=2", [])
            .unwrap();
        let original = fs::read(&path).unwrap();
        let old_key = fs::read(&key).unwrap();
        let saved = load(&directory).unwrap();
        fs::write(&file, &available).unwrap();

        let mut state = AppState::default();
        let mut worker = local_worker(directory.clone(), &home);
        until(&mut state, &mut worker, |s| s.history.problem.is_some());
        assert_eq!(state.history.problem, Some(HistoryError::RebuildRequired));
        assert!(state.history.latest.is_none());
        assert!(!path.exists());
        assert!(fs::read(&isolated).unwrap() == original);
        assert!(fs::read(&key).unwrap() == old_key);
        assert_eq!(load(&directory).unwrap(), saved);

        allow(&mut state, &mut worker);
        until(&mut state, &mut worker, |s| total(s) == Some(14_600));
        stop(worker);
        assert!(!isolated.exists());
        assert!(fs::read(key).unwrap() != old_key);
        assert_eq!(load(&directory).unwrap(), saved);
        assert_eq!(fs::read_to_string(file).unwrap(), available);
    });
}

#[test]
fn failed_unlink_keeps_the_disabled_marker_and_recovers_on_a_new_worker() {
    use std::os::windows::fs::OpenOptionsExt;

    with_history(|directory, home, file| {
        let db = directory.database().unwrap();
        let key = db.with_file_name("index.key");
        let (mut state, mut workers) = indexed_worker(&directory, &home, &file);

        let lease = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&key)
            .unwrap();
        state.update(Event::Command(Command::DisableHistory), &[]);
        state.update(Event::Command(Command::ConfirmRemoval), &[]);
        until(&mut state, &mut workers, AppState::settled);

        assert!(state.history.cleanup_failed);
        assert!(load(&directory).unwrap().pending_cleanup);
        assert!(db.exists() && key.exists());
        assert!(state.history.plan().is_none());
        stop(workers);
        drop(lease);

        let mut state = AppState::default();
        let mut workers = local_worker(directory.clone(), &home);
        until(&mut state, &mut workers, AppState::settled);

        assert!(!load(&directory).unwrap().pending_cleanup);
        assert!(!db.exists() && !key.exists());
        assert!(file.exists());
        stop(workers);
    });
}

#[test]
fn a_future_record_reaches_the_ui_without_more_writes_or_notifications() {
    with_history(|directory, home, file| {
        let mut state = AppState::default();
        let mut worker = local_worker(directory, &home);
        let future = jiff::Timestamp::now()
            .checked_add(Duration::from_secs(2))
            .unwrap();
        fs::write(&file, record_at(1, future)).unwrap();

        allow(&mut state, &mut worker);
        until(&mut state, &mut worker, |s| total(s) == Some(14_600));
        stop(worker);

        let observation = state.history.latest.as_ref().unwrap();
        assert!(observation.summaries[0].cutoff_ms > future.as_millisecond());
    });
}

#[test]
#[ignore = "Wait for a live worker to revalidate the retention clock after a long absence"]
fn calendar_notifications_cannot_release_the_worker_retention_hold_early() {
    use jiff::Timestamp;
    use jiff::tz::TimeZone;

    use crate::app::view::View;
    use crate::runtime::local::History;

    with_history(|directory, home, file| {
        let prefs = Preferences {
            history: Some(sources::history_folder(&home).unwrap().scope),
            ..Default::default()
        };
        assert!(save(&directory, &prefs));
        let database = directory.database().unwrap();
        let key = directory.index_key().unwrap();
        let old = Timestamp::now()
            .checked_sub(Duration::from_secs(36 * 86_400))
            .unwrap();
        fs::write(&file, record_at(1, old)).unwrap();
        let mut history = History::open(&home, &database, key, old, TimeZone::UTC).unwrap();
        while history.busy() {
            history.step(old, || false).unwrap();
        }
        drop(history);
        fs::remove_file(file).unwrap();

        let count = || {
            rusqlite::Connection::open(&database)
                .unwrap()
                .query_row("SELECT count(*) FROM fact", [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(count(), 1);
        let start = Instant::now();
        let mut state = AppState::default();
        let mut workers = local_worker(directory, &home);
        until(&mut state, &mut workers, |s| s.history.latest.is_some());
        for _ in 0..3 {
            state.update(Event::ClockChanged, &[]);
            assert!(state.history.latest.is_none());
            until(&mut state, &mut workers, |s| s.history.latest.is_some());
            let view = View::new(&state);

            assert_eq!(view.local.title, "Indexing history…");
            assert_eq!(view.usage.unwrap().tokens, "—");
            assert_eq!(count(), 1);
        }

        until(&mut state, &mut workers, |s| total(s) == Some(0));
        let elapsed = start.elapsed();
        stop(workers);

        assert!(elapsed >= Duration::from_secs(5));
        assert_eq!(count(), 0);
        assert_eq!(View::new(&state).usage.unwrap().tokens, "0");
        println!("Confirmed history expiry after {elapsed:?}");
    });
}

mod cleanup;
mod preferences;
mod restart;

use std::fs;
use std::mem::DropGuard;
use std::time::{Duration, Instant};

use super::*;
use crate::app::preferences::Problem;
use crate::app::{AppState, Command};
use crate::platform::local::Instance;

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
fn preference_worker_saves_actual_startup_and_placement_then_reopens_without_enabling() {
    fixture("save", |directory| {
        let mut state = AppState::default();
        let mut worker =
            Workers::with_startup(directory.clone(), |change| Some(change.unwrap_or(false)))
                .unwrap();
        round_trip(&mut state, &mut worker);
        assert!(directory.read_settings().unwrap().is_none());

        state.update(Event::Command(Command::TrayOnly), &[]);
        state.update(Event::Command(Command::Lock), &[]);
        state.update(Event::Command(Command::Startup), &[]);
        round_trip(&mut state, &mut worker);
        stop(worker);

        let expected = state.prefs;
        assert!(expected.startup && expected.locked && expected.tray_only);
        let mut next = AppState::default();
        let mut worker = Workers::with_startup(directory, |change| {
            assert_eq!(change, None);
            Some(false)
        })
        .unwrap();
        round_trip(&mut next, &mut worker);

        assert_eq!(next.prefs, expected);
        assert_eq!(next.persistence.registered, Some(false));
        stop(worker);
    });
}

#[test]
fn explicit_recovery_replaces_only_the_damaged_settings() {
    fixture("recover", |directory| {
        let original = br#"{"version":50,"new-data":"fixture-sentinel"}"#;
        directory.write_settings(original).unwrap();
        let mut worker = Workers::with_startup(directory.clone(), |_| Some(false)).unwrap();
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

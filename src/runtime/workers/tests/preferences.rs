//! Public worker operations against a disposable settings file.

use std::os::windows::fs::OpenOptionsExt;
use std::sync::mpsc::TryRecvError;

use super::*;
use crate::account_fixture::snapshot;
use crate::app::connection::Clock;
use crate::app::preferences::Registration::{Absent, Disabled, Enabled, Foreign, Unreadable};
use crate::app::preferences::StartupAction::{Check, Disable, Enable};
use crate::app::preferences::StartupResult::{Applied, Denied, Observed};
use crate::app::preferences::{ReadError, SavedAccess, SavedHistory};
use crate::app::presentation::Desktop;
use crate::app::schedule::Now;
use crate::app::view::View;
use crate::app::{EffectMode, WidgetScale};
use crate::domain::account::Action;
use crate::runtime::sync;

const NEWER: &[u8] = br#"{"version":50,"new-data":"fixture-sentinel"}"#;

fn authorized() -> Preferences {
    Preferences {
        account: Some(Binding {
            home: [1; 32],
            cli: [2; 32],
        }),
        history: Some([3; 32]),
        ..Default::default()
    }
}

fn next_reply(workers: &Workers) -> Reply {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(reply) = workers.replies.try_recv() {
            return reply;
        }

        let left = deadline
            .checked_duration_since(Instant::now())
            .expect("worker stalled");
        workers.signal().wait(None, None, Some(left)).unwrap();
    }
}

// Read acknowledgements deliberately precede private index maintenance.
// Simulate a separate writer that waits for the checked handle to close.
fn external_edit(mut edit: impl FnMut() -> io::Result<()>) {
    let start = Instant::now();
    loop {
        match edit() {
            Ok(()) => return,
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32)) => {
                assert!(start.elapsed() < Duration::from_secs(2), "{error}");
                thread::sleep(Duration::from_millis(1));
            }
            Err(error) => panic!("external edit failed: {error}"),
        }
    }
}

fn replace(directory: &Directory, prefs: &Preferences) {
    let data = settings::encode(prefs).unwrap();
    replace_bytes(directory, &data);
}

fn replace_bytes(directory: &Directory, data: &[u8]) {
    let path = directory.settings_path();
    let temp = path.with_file_name("external.tmp");
    fs::write(&temp, data).unwrap();
    external_edit(|| fs::rename(&temp, &path));
}

#[test]
fn a_preference_edit_cannot_replace_newer_settings_or_restore_permissions() {
    fixture("save-conflict", |directory| {
        assert!(save(&directory, &authorized()));
        let mut workers = Workers::with_startup(directory.clone(), no_startup).unwrap();
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        assert!(state.connection.bound.is_some());
        assert!(state.history.plan().is_some());

        replace_bytes(&directory, NEWER);
        state.update(Event::Command(Command::Quiet), &[]);
        round_trip(&mut state, &mut workers);
        stop(workers);

        assert_eq!(load(&directory), Err(ReadError::Newer));
        assert!(state.connection.bound.is_none());
        assert!(state.history.plan().is_none());
        assert_eq!(directory.read_settings().unwrap().unwrap(), NEWER);
    });
}

#[test]
fn an_old_confirmation_cannot_reset_a_different_settings_file() {
    fixture("recover-conflict", |directory| {
        directory.write_settings(b"{invalid").unwrap();
        let mut workers = Workers::with_startup(directory.clone(), no_startup).unwrap();
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        assert_eq!(
            state.persistence.problem,
            Some(Problem::Read(ReadError::Invalid))
        );

        replace_bytes(&directory, NEWER);
        state.update(Event::Command(Command::RecoverPreferences), &[]);
        round_trip(&mut state, &mut workers);
        stop(workers);

        assert_eq!(load(&directory), Err(ReadError::Newer));
        assert_eq!(directory.read_settings().unwrap().unwrap(), NEWER);
    });
}

#[test]
fn failed_startup_enable_needs_a_real_retry() {
    retry_startup("enable", false);
}

#[test]
fn failed_startup_disable_needs_a_real_retry() {
    retry_startup("disable", true);
}

fn startup_worker<const N: usize>(
    directory: &Directory,
    steps: [(StartupAction, StartupResult); N],
) -> Workers {
    let mut steps = steps.into_iter();
    Workers::with_startup(directory.clone(), move |request| {
        let (expected, result) = steps.next().expect("unexpected startup operation");
        assert_eq!(request, expected);
        result
    })
    .unwrap()
}

fn retry_startup(name: &str, enabled: bool) {
    fixture(name, |directory| {
        let (original, action, target) = if enabled {
            (Enabled, Disable, Absent)
        } else {
            (Absent, Enable, Enabled)
        };
        let prefs = Preferences {
            startup: enabled,
            ..Default::default()
        };
        assert!(save(&directory, &prefs));
        let before = directory.read_settings().unwrap();
        let mut workers = startup_worker(
            &directory,
            [
                (Check, Observed(original)),
                (action, Denied(original)),
                (action, Applied(target)),
            ],
        );
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);

        state.update(Event::Command(Command::Startup(action)), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(state.persistence.registration, original);
        assert_eq!(directory.read_settings().unwrap(), before);
        assert_eq!(state.prefs, prefs);

        // Retrying file persistence cannot clear or replay a failed Windows write.
        state.update(Event::Command(Command::RetryPreferences), &[]);
        assert!(state.settled());
        assert!(state.persistence.warning().is_some());
        let retry = state.persistence.startup_command().unwrap();
        assert_eq!(retry, Command::RetryStartup(action));
        state.update(Event::Command(retry), &[]);
        assert_eq!(state.pending(), Some(Operation::Startup(action)));
        assert!(state.persistence.warning().is_some());
        round_trip(&mut state, &mut workers);
        stop(workers);

        assert_eq!(state.persistence.warning(), None);
        assert_eq!(state.persistence.registration, target);
        assert_eq!(load(&directory).unwrap().startup, !enabled);
    });
}

#[test]
fn startup_retry_retires_the_request_when_the_registration_changes() {
    for changed in [Disabled, Foreign, Unreadable] {
        fixture("startup-changed", |directory| {
            let prefs = Preferences {
                startup: true,
                ..Default::default()
            };
            assert!(save(&directory, &prefs));
            let before = directory.read_settings().unwrap();
            let mut workers = startup_worker(
                &directory,
                [
                    (Check, Observed(Enabled)),
                    (Disable, Denied(Enabled)),
                    (Disable, Observed(changed)),
                    (Check, Observed(Enabled)),
                ],
            );
            let mut state = AppState::default();
            round_trip(&mut state, &mut workers);
            for command in [Command::Startup(Disable), Command::RetryStartup(Disable)] {
                assert_eq!(state.persistence.startup_command(), Some(command));
                state.update(Event::Command(command), &[]);
                round_trip(&mut state, &mut workers);
            }
            assert_eq!(state.persistence.registration, changed);
            assert_eq!(
                state.persistence.startup_command(),
                Some(Command::Startup(Check))
            );
            assert!(state.persistence.warning().is_some());

            state.update(Event::Command(Command::Startup(Check)), &[]);
            round_trip(&mut state, &mut workers);
            stop(workers);
            assert_eq!(
                state.persistence.startup_command(),
                Some(Command::Startup(Disable))
            );
            state.update(Event::Command(Command::RetryStartup(Disable)), &[]);
            assert!(state.settled());
            assert_eq!(state.prefs, prefs);
            assert_eq!(directory.read_settings().unwrap(), before);
        });
    }
}

#[test]
fn startup_retry_cannot_cross_an_external_settings_replacement() {
    fixture("startup-conflict", |directory| {
        assert!(save(&directory, &Preferences::default()));
        let mut workers = startup_worker(
            &directory,
            [(Check, Observed(Absent)), (Enable, Denied(Absent))],
        );
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        state.update(Event::Command(Command::Startup(Enable)), &[]);
        round_trip(&mut state, &mut workers);
        let retry = state.persistence.startup_command().unwrap();
        assert_eq!(retry, Command::RetryStartup(Enable));

        replace_bytes(&directory, NEWER);
        state.update(Event::Command(retry), &[]);
        round_trip(&mut state, &mut workers);
        stop(workers);
        assert!(state.persistence.can_reload());
        assert_eq!(state.persistence.startup_command(), None);
        assert_eq!(directory.read_settings().unwrap().unwrap(), NEWER);
    });
}

#[test]
fn creating_settings_during_a_startup_attempt_invalidates_its_reply() {
    fixture("startup-created", |directory| {
        let writer = directory.clone();
        let workers = Workers::with_startup(directory.clone(), move |action| {
            if action == Check {
                return Observed(Absent);
            }
            assert_eq!(action, Enable);
            writer.write_settings(NEWER).unwrap();
            Applied(Enabled)
        })
        .unwrap();
        // Drain both launch replies before racing the first settings creation.
        assert!(workers.submit(Operation::Read).is_some());
        let read = next_reply(&workers);
        let probe = next_reply(&workers);
        assert!(workers.submit(Operation::Startup(Enable)).is_some());
        let reply = next_reply(&workers);
        stop(workers);

        assert!(matches!(
            read,
            Reply::Preferences(Outcome::Read(Ok(_), Absent))
        ));
        assert!(matches!(probe, Reply::IndexStatus(Ok(false))));
        assert!(matches!(reply, Reply::SettingsChanged(_)));
        assert_eq!(directory.read_settings().unwrap().unwrap(), NEWER);
    });
}

#[test]
fn startup_registration_cannot_delay_publication_of_a_stale_grant() {
    fixture("registration-race", |directory| {
        assert!(save(&directory, &authorized()));
        let replace = directory.clone();
        let mut workers = Workers::with_startup(directory, move |action| {
            assert_eq!(action, Check);
            replace.write_settings(NEWER).unwrap();
            Observed(Absent)
        })
        .unwrap();

        assert!(workers.submit(Operation::Read).is_some());
        let reply = next_reply(&workers);
        let start = Instant::now();
        while !workers.shutdown() {
            workers.drain();
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(1));
        }

        assert!(matches!(
            reply,
            Reply::Preferences(Outcome::Read(Err(ReadError::Newer), _))
        ));
    });
}

// Inspect accepted queries without starting Codex or consulting the user's profile.
fn capture_queries(workers: &mut Workers) -> Receiver<Query> {
    let (queries, inbox) = mailbox::channel(mailbox::COMMANDS).unwrap();
    workers.queries = Some(queries);
    inbox
}

#[test]
fn local_activity_dispatches_one_peer_per_permitted_refresh() {
    fixture("activity", |directory| {
        assert!(save(&directory, &authorized()));
        let mut workers = Workers::isolated(&directory);
        sync::with_peer("activity", |exe, home| {
            replay_activity(&mut workers, exe, home)
        });
        stop(workers);
    });
}

fn replay_activity(workers: &mut Workers, exe: &Path, home: &Path) {
    let mut state = AppState::default();
    round_trip(&mut state, workers);

    let inbox = capture_queries(workers);
    let clock = |at| Clock {
        now: Now {
            unix: at as i64,
            elapsed: Duration::from_secs(at),
        },
        ..Clock::default()
    };
    let mut scheduled = Vec::new();
    let mut reaped = Vec::new();
    let mut modes = ["storm", "stale", "read", "burst"].into_iter();
    let mut dispatch = |state: &mut AppState, workers: &mut Workers, at: u64| {
        state.update_at(Event::Tick, &[], clock(at));
        let Some(request) = state.connection.account.due(state.clock.now) else {
            return;
        };
        scheduled.push((at, request.id));
        let binding = state.connection.bound.unwrap();
        assert!(workers.begin(request, binding));
        assert!(!workers.begin(request, binding));
        state.update(Event::Started(request), &[]);

        let query = inbox.try_recv().unwrap();
        assert_eq!(query.request, request);
        assert_eq!(query.request.action, Action::Refresh);
        assert!(matches!(inbox.try_recv(), Err(TryRecvError::Empty)));
        let mode = modes.next().expect("unexpected extra child");
        let (read, _) = sync::checked_read(exe, home, mode);
        reaped.push(query.request.id);
        assert!(workers.out.complete(Reply::Account(query.request, read)));
    };

    dispatch(&mut state, workers, 0);
    round_trip(&mut state, workers);
    assert_eq!(View::new(&state).limits[0].remaining, Some(74));

    for at in [150, 151] {
        state.connection.account.local_activity(clock(at).now);
        dispatch(&mut state, workers, at);
    }
    dispatch(&mut state, workers, 152);
    dispatch(&mut state, workers, 153);

    // The t=153 reply stayed queued during the last write. Its 180-second
    // server delay starts on delivery and survives hiding and revealing.
    state.connection.account.local_activity(clock(154).now);
    dispatch(&mut state, workers, 154);
    round_trip(&mut state, workers);
    assert!(View::new(&state).stale);
    assert_eq!(state.connection.account.last_success(), Some(0));
    for (at, fullscreen) in [(160, true), (300, false)] {
        state.update_at(
            Event::Desktop {
                observation: Desktop {
                    fullscreen,
                    ..Default::default()
                },
                external_change: true,
            },
            &[],
            clock(at),
        );
        assert_eq!(
            state.connection.account.next(state.clock.now).is_none(),
            fullscreen
        );
        dispatch(&mut state, workers, at);
    }
    state.connection.account.local_activity(clock(333).now);
    dispatch(&mut state, workers, 333);
    dispatch(&mut state, workers, 334);
    round_trip(&mut state, workers);
    let view = View::new(&state);
    assert!(!view.stale);
    assert_eq!(view.limits[0].remaining, Some(38));

    // The peer exited successfully but permission disappears before delivery.
    state.connection.account.local_activity(clock(454).now);
    dispatch(&mut state, workers, 456);
    state.update(Event::Command(Command::Disconnect), &[]);
    workers.cancel_unless(state.connection.account.active());
    round_trip(&mut state, workers);
    dispatch(&mut state, workers, 600);

    assert_eq!(scheduled, [(0, 1), (153, 2), (334, 3), (456, 4)]);
    assert_eq!(reaped, [1, 2, 3, 4]);
    assert!(workers.idle());
    assert!(View::new(&state).limits.is_empty());
    assert!(state.history.plan().is_some());
}

#[test]
fn conflicts_cancel_account_work_even_when_the_ui_is_not_draining() {
    fixture("pending-account", |directory| {
        assert!(save(&directory, &authorized()));
        let mut workers = Workers::with_startup(directory.clone(), no_startup).unwrap();
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);

        let held = capture_queries(&mut workers);
        let binding = state.connection.bound.unwrap();
        let start = |state: &mut AppState, workers: &mut Workers| {
            let request = state.connection.account.due(state.clock.now).unwrap();
            assert!(workers.begin(request, binding));
            state.update(Event::Started(request), &[]);
            held.try_recv().unwrap()
        };

        let first = start(&mut state, &mut workers);
        state.update(Event::Command(Command::Lock), &[]);
        round_trip(&mut state, &mut workers);
        assert!(!first.cancel.load(Ordering::Acquire));
        let current = snapshot("current-workspace");
        let reply = Reply::Account(first.request, Ok(current.clone()).into());
        assert!(workers.out.complete(reply));
        round_trip(&mut state, &mut workers);
        assert_eq!(state.connection.account.snapshot(), Some(&current));

        state.update(Event::Command(Command::Refresh), &[]);
        let query = start(&mut state, &mut workers);
        replace_bytes(&directory, NEWER);
        let changed = next_reply(&workers);
        assert!(matches!(changed, Reply::SettingsChanged(_)));
        assert!(query.cancel.load(Ordering::Acquire));

        // The Codex worker can finish just before revocation. Deliver that reply
        // first, while the reducer still knows only the original settings.
        let delay = Duration::from_secs(600);
        let read = AccountRead {
            result: Ok(snapshot("revoked-workspace")),
            retry_after: Some(delay),
        };
        assert!(workers.out.complete(Reply::Account(query.request, read)));
        round_trip(&mut state, &mut workers);
        assert!(workers.idle());
        assert_eq!(state.connection.bound, Some(binding));
        assert!(state.connection.account.snapshot().is_none());
        assert_eq!(state.connection.account.failure(), Some(Failure::Cancelled));
        assert_eq!(state.connection.account.retry_deadline(), Some(delay));

        let restarted = workers.begin(query.request, binding);
        assert!(workers.out.complete(changed));
        round_trip(&mut state, &mut workers);
        stop(workers);

        assert!(!restarted);
        assert_eq!(state.persistence.problem, Some(Problem::Changed));
        assert!(state.connection.account.active().is_none());
        assert!(state.history.plan().is_none());
    });
}

#[test]
fn live_replacement_closes_the_index_until_the_exact_file_is_reviewed() {
    with_history(|directory, home, file| {
        fs::write(&file, record(1)).unwrap();
        let db = directory.database().unwrap();
        let mut workers = local_worker(directory.clone(), &home);
        let mut state = AppState::default();
        allow(&mut state, &mut workers);
        until(&mut state, &mut workers, |s| total(s) == Some(14_600));
        let previous = state.history.latest.take().unwrap();
        let ticket = previous.ticket;

        // Same bytes under a new file ID. No UI command triggers the detection.
        let prefs = state.prefs.clone();
        let started = Instant::now();
        replace(&directory, &prefs);
        until(&mut state, &mut workers, |s| {
            s.persistence.problem == Some(Problem::Changed)
        });
        println!(
            "External replacement to source shutdown in {:?}",
            started.elapsed()
        );
        assert!(state.history.plan().is_none());
        assert!(state.history.latest.is_none());
        assert!(!state.may_clear_history() && !state.may_enable_history());

        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(db)
            .unwrap();
        state.update(Event::Command(Command::ReloadPreferences), &[]);
        until(&mut state, &mut workers, AppState::settled);
        assert_eq!(state.persistence.reviewed(), Some((&prefs).into()));
        assert!(state.history.plan().is_none());
        assert!(!state.persistence.writable());
        drop(held);

        state.update(Event::Command(Command::ConfirmReload), &[]);
        until(&mut state, &mut workers, |s| total(s) == Some(14_600));
        let active = state.history.plan().unwrap().ticket;
        assert_ne!(active.generation, ticket.generation);
        state.update(Event::UsageObserved(previous), &[]);
        state.update(
            Event::HistoryFailed(ticket, HistoryError::ScopeChanged),
            &[],
        );
        assert_eq!(state.history.latest.as_ref().unwrap().ticket, active);
        assert_eq!(state.prefs, prefs);
        stop(workers);
    });
}

#[test]
fn missing_settings_are_observed_and_a_preview_is_never_an_account_grant() {
    fixture("review", |directory| {
        let mut workers = Workers::with_startup(directory.clone(), no_startup).unwrap();
        let mut state = AppState::default();
        until(&mut state, &mut workers, AppState::settled);
        let mut next = Preferences {
            account: authorized().account,
            ..Default::default()
        };
        replace(&directory, &next);
        until(&mut state, &mut workers, |s| {
            s.persistence.problem.is_some()
        });
        assert_eq!(state.persistence.problem, Some(Problem::Changed));

        for action in [
            Command::RetryPreferences,
            Command::RecoverPreferences,
            Command::Refresh,
            Command::ConfirmReload,
            Command::Startup(Enable),
            Command::RetryStartup(Enable),
            Command::Startup(Check),
        ] {
            state.update(Event::Command(action), &[]);
            assert!(state.pending().is_none());
            assert!(state.connection.bound.is_none());
        }

        state.update(Event::Command(Command::ReloadPreferences), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(state.persistence.reviewed(), Some((&next).into()));
        assert!(state.connection.bound.is_none());
        assert!(state.connection.account.due(state.clock.now).is_none());

        // Identical disclosure, different file. Queue the user's answer before
        // draining the second notification. The first approval cannot cross over.
        next.locked = true;
        replace(&directory, &next);
        state.update(Event::Command(Command::ConfirmReload), &[]);
        assert_eq!(state.pending(), Some(Operation::Apply));
        round_trip(&mut state, &mut workers);
        assert_eq!(state.persistence.problem, Some(Problem::Changed));
        assert!(state.connection.bound.is_none());
        assert_eq!(state.persistence.reviewed(), None);

        state.update(Event::Command(Command::ReloadPreferences), &[]);
        round_trip(&mut state, &mut workers);
        state.update(Event::Command(Command::ConfirmReload), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(state.prefs, next);
        assert_eq!(state.connection.bound, next.account);
        assert_eq!(load(&directory), Ok(next));
        stop(workers);
    });
}

#[test]
fn deletion_reloads_defaults_without_writing_a_new_file() {
    fixture("missing", |directory| {
        let path = directory.settings_path();
        assert!(save(&directory, &authorized()));
        let mut workers = Workers::isolated(&directory);
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        let old = state.connection.account.due(state.clock.now).unwrap();
        state.update(Event::Started(old), &[]);
        state.update(Event::Command(Command::DisableHistory), &[]);

        external_edit(|| fs::remove_file(&path));
        until(&mut state, &mut workers, |s| {
            s.persistence.problem.is_some()
        });
        assert_eq!(state.persistence.problem, Some(Problem::Changed));
        assert!(state.connection.bound.is_none() && state.history.plan().is_none());
        state.update(Event::Command(Command::ConfirmRemoval), &[]);
        state.update(Event::Observed(old, Err(Failure::HomeChanged).into()), &[]);
        assert!(!state.prefs.pending_cleanup);
        assert!(!state.connection.home_changed);

        state.update(Event::Command(Command::ReloadPreferences), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(state.persistence.reviewed(), Some(SavedAccess::Missing));
        state.update(Event::Command(Command::ConfirmReload), &[]);
        round_trip(&mut state, &mut workers);
        stop(workers);

        assert_eq!(state.prefs, Preferences::default());
        assert!(state.persistence.writable());
        assert!(!path.exists());
    });
}

#[test]
fn pending_cleanup_waits_for_explicit_reload_before_removing_data() {
    fixture("pending-preview", |directory| {
        let path = directory.database().unwrap().with_file_name("index.key");
        fs::write(&path, "private-sentinel").unwrap();
        let mut workers = Workers::isolated(&directory);
        let mut state = AppState::default();
        until(&mut state, &mut workers, |s| s.history.residual.is_some());

        let pending = Preferences {
            pending_cleanup: true,
            ..Default::default()
        };
        replace(&directory, &pending);
        until(&mut state, &mut workers, |s| {
            s.persistence.problem.is_some()
        });
        state.update(Event::Command(Command::ReloadPreferences), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(
            state.persistence.reviewed(),
            Some(SavedAccess::Saved {
                account: false,
                history: SavedHistory::Cleanup
            })
        );
        assert!(!state.prefs.pending_cleanup && path.exists());

        state.update(Event::Command(Command::ConfirmReload), &[]);
        round_trip(&mut state, &mut workers);
        assert!(!path.exists());
        assert_eq!(load(&directory), Ok(Preferences::default()));
        stop(workers);
    });
}

#[test]
fn a_replaced_cleanup_marker_invalidates_even_an_already_queued_removal() {
    fixture("obsolete-removal", |directory| {
        let path = directory.database().unwrap().with_file_name("index.key");
        fs::write(&path, "private-sentinel").unwrap();
        let marker = Preferences {
            pending_cleanup: true,
            ..Default::default()
        };
        assert!(save(&directory, &marker));
        let mut workers = Workers::isolated(&directory);
        assert!(workers.submit(Operation::Read).is_some());
        assert!(matches!(
            next_reply(&workers),
            Reply::Preferences(Outcome::Read(Ok(_), _))
        ));

        replace(&directory, &marker);
        assert!(workers.submit(Operation::ClearIndex).is_some());
        let changed = next_reply(&workers);
        assert!(matches!(changed, Reply::SettingsChanged(_)));
        assert!(workers.out.complete(changed));
        assert!(matches!(
            workers.drain().as_slice(),
            [Event::Completed(Outcome::Changed)]
        ));

        assert!(workers.submit(Operation::Review).is_some());
        assert!(matches!(
            next_reply(&workers),
            Reply::Preferences(Outcome::Reviewed(Ok(_)))
        ));
        stop(workers);
        assert_eq!(fs::read_to_string(path).unwrap(), "private-sentinel");
        assert_eq!(load(&directory), Ok(marker));
    });
}

#[test]
fn temporary_read_failure_requires_a_fresh_preview_and_never_offers_reset() {
    fixture("locked-read", |directory| {
        let prefs = Preferences {
            account: authorized().account,
            ..Default::default()
        };
        assert!(save(&directory, &prefs));
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(directory.settings_path())
            .unwrap();
        let mut workers = Workers::isolated(&directory);
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);

        assert_eq!(
            state.persistence.problem,
            Some(Problem::Read(ReadError::Unreadable))
        );
        state.update(Event::Command(Command::RecoverPreferences), &[]);
        assert!(state.settled());
        state.update(Event::Command(Command::ReloadPreferences), &[]);
        round_trip(&mut state, &mut workers);
        assert!(state.persistence.can_reload());
        assert!(state.persistence.reviewed().is_none());
        assert!(state.connection.bound.is_none());

        drop(held);
        state.update(Event::Command(Command::ReloadPreferences), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(state.persistence.reviewed(), Some((&prefs).into()));
        assert!(state.connection.bound.is_none());
        state.update(Event::Command(Command::ConfirmReload), &[]);
        round_trip(&mut state, &mut workers);
        stop(workers);

        assert_eq!(state.connection.bound, prefs.account);
        assert_eq!(load(&directory), Ok(prefs));
    });
}

#[test]
fn a_newer_file_found_on_reload_needs_a_separate_reset() {
    fixture("reload-newer", |directory| {
        let mut workers = Workers::with_startup(directory.clone(), |action| {
            assert_eq!(action, Check);
            Observed(Enabled)
        })
        .unwrap();
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        replace_bytes(&directory, NEWER);
        until(&mut state, &mut workers, |s| s.persistence.can_reload());

        state.update(Event::Command(Command::ReloadPreferences), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(
            state.persistence.problem,
            Some(Problem::Read(ReadError::Newer))
        );
        assert!(state.persistence.reviewed().is_none());
        state.update(Event::Command(Command::ConfirmReload), &[]);
        assert!(state.settled());
        assert_eq!(directory.read_settings().unwrap().unwrap(), NEWER);

        state.update(Event::Command(Command::RecoverPreferences), &[]);
        round_trip(&mut state, &mut workers);
        stop(workers);
        assert_eq!(load(&directory), Ok(Preferences::default()));
        assert_eq!(state.persistence.registration, Enabled);
        assert!(state.connection.bound.is_none() && state.history.plan().is_none());
    });
}

#[test]
fn an_in_place_edit_of_the_same_length_retires_a_saved_account() {
    use std::io::Write;

    fixture("same-length", |directory| {
        let mut prefs = Preferences {
            account: authorized().account,
            ..Default::default()
        };
        assert!(save(&directory, &prefs));
        let mut workers = Workers::isolated(&directory);
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        assert_eq!(state.connection.bound, prefs.account);

        prefs.account.as_mut().unwrap().home = [9; 32];
        let bytes = settings::encode(&prefs).unwrap();
        let path = directory.settings_path();
        assert_eq!(fs::metadata(&path).unwrap().len(), bytes.len() as u64);
        external_edit(|| {
            fs::OpenOptions::new()
                .write(true)
                .open(&path)?
                .write_all(&bytes)
        });
        until(&mut state, &mut workers, |s| {
            s.persistence.problem.is_some()
        });
        assert_eq!(state.persistence.problem, Some(Problem::Changed));
        assert!(state.connection.bound.is_none());
        assert_eq!(load(&directory), Ok(prefs));
        stop(workers);
    });
}

#[test]
fn recovery_after_a_busy_file_keeps_later_edits_separate() {
    fixture("busy-reset", |directory| {
        directory.write_settings(NEWER).unwrap();
        let mut workers = Workers::isolated(&directory);
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        let hold = directory.settings().unwrap();

        state.update(Event::Command(Command::RecoverPreferences), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(state.persistence.problem, Some(Problem::Write));
        assert!(!state.may_connect() && !state.may_enable_history());
        assert_eq!(directory.read_settings().unwrap().unwrap(), NEWER);
        let view = crate::app::view::View::new(&state);
        assert_eq!(view.notice.action.unwrap().0, Command::RetryPreferences);
        assert_eq!(view.local.action, view.notice.action);

        drop(hold);
        state.update(Event::Command(Command::Quiet), &[]);
        state.update(Event::Command(Command::RetryPreferences), &[]);
        round_trip(&mut state, &mut workers);
        stop(workers);
        assert!(state.persistence.writable());
        assert!(state.prefs.quiet);
        assert_eq!(load(&directory), Ok(state.prefs));
    });
}

#[test]
fn a_sharing_conflict_on_an_unchanged_file_keeps_save_retry_available() {
    fixture("busy-settings", |directory| {
        let original = Preferences {
            locked: true,
            startup: true,
            history_paused: true,
            ..authorized()
        };
        assert!(save(&directory, &original));
        let mut workers = Workers::isolated(&directory);
        let mut state = AppState::default();
        round_trip(&mut state, &mut workers);
        let hold = directory.settings().unwrap();

        state.update(Event::Command(Command::Quiet), &[]);
        state.update(Event::Command(Command::CompactApi), &[]);
        state.update(Event::Command(Command::Animations(EffectMode::Off)), &[]);
        state.update(Event::Command(Command::Transparency(EffectMode::On)), &[]);
        state.update(Event::Command(Command::Scale(WidgetScale::Percent90)), &[]);
        round_trip(&mut state, &mut workers);
        assert_eq!(state.persistence.problem, Some(Problem::Write));
        assert!(state.prefs.compact_api);
        assert_eq!(state.prefs.animations, EffectMode::Off);
        assert_eq!(state.prefs.transparency, EffectMode::On);
        assert_eq!(state.prefs.widget_scale, WidgetScale::Percent90);
        assert_eq!(load(&directory).unwrap(), original);

        drop(hold);
        state.update(Event::Command(Command::RetryPreferences), &[]);
        round_trip(&mut state, &mut workers);
        stop(workers);
        assert_eq!(state.persistence.problem, None);
        let saved = Preferences {
            quiet: true,
            compact_api: true,
            animations: EffectMode::Off,
            transparency: EffectMode::On,
            widget_scale: WidgetScale::Percent90,
            ..original
        };
        assert_eq!(load(&directory).unwrap(), saved);

        let mut restarted = AppState::default();
        let mut workers = Workers::isolated(&directory);
        round_trip(&mut restarted, &mut workers);
        assert_eq!(restarted.prefs, saved);
        assert!(restarted.settled());
        stop(workers);
    });
}

#[cfg(test)]
#[path = "../../../../tests/support/settings_benchmark.rs"]
mod benchmark;

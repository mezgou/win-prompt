use std::time::Duration;

use super::*;
use crate::app::Preferences;
use crate::app::connection::Location;
use crate::app::history::Folder;
use crate::app::preferences::StartupAction::{Check, Disable, Enable};
use crate::app::preferences::{Operation, Outcome, Registration, StartupResult};
use crate::app::presentation::Desktop;
use crate::app::view::Sample;
use crate::domain::account::{AccountKind, AccountSnapshot, Action, Failure};
use crate::domain::usage::HistoryError;
use crate::platform::shell::MenuItem;

const BINDING: Binding = Binding {
    home: [1; 32],
    cli: [2; 32],
};
const ROOT: Digest = [3; 32];
const PATH: &str = r"C:\Fabricated\Private-folder-sentinel";

fn complete(state: &mut AppState, outcome: Outcome) {
    let operation = state.pending().unwrap();
    state.update(Event::Accepted(operation), &[]);
    state.update(Event::Completed(outcome), &[]);
}

fn failed(prefs: Preferences) -> AppState {
    let mut state = AppState::default();
    complete(&mut state, Outcome::Read(Ok(prefs), Registration::Absent));
    state.update(Event::DrawingFailed(true), &[]);
    state
}

fn choose(state: &mut AppState, command: Command) {
    state.update(Event::Command(command), &[]);
}

fn question(state: &AppState, revision: usize) -> Recovery {
    let current = Question::new(state).unwrap();
    Recovery {
        revision,
        current: Some(current),
    }
}

fn commands(state: &AppState) -> Vec<Command> {
    Ui::items(state)
        .iter()
        .flat_map(MenuItem::actions)
        .copied()
        .map(|(command, label, _)| {
            assert!(!label.contains(PATH));
            command
        })
        .collect()
}

#[test]
fn effect_submenus_check_independent_choices_even_without_a_renderer() {
    use crate::app::EffectMode::{Off, On, System};

    let mut state = failed(Preferences::default());
    for animation in [System, On, Off] {
        choose(&mut state, Command::Animations(animation));
        for transparency in [System, On, Off] {
            choose(&mut state, Command::Transparency(transparency));
            let menu = Ui::items(&state);
            let check = |title: &str, action: fn(_) -> Command, selected| {
                let options = menu.iter().find_map(|entry| match entry {
                    MenuItem::Submenu(name, options) if *name == title => Some(options),
                    _ => None,
                });
                assert_eq!(
                    options.unwrap().as_slice(),
                    [
                        (action(System), "&System", selected == System),
                        (action(On), "&On", selected == On),
                        (action(Off), "O&ff", selected == Off),
                    ]
                );
            };
            check("&Animations", Command::Animations, animation);
            check("&Transparency", Command::Transparency, transparency);
        }
    }
}

#[test]
fn compact_api_check_mark_changes_without_enabling_either_source() {
    let mut state = failed(Preferences::default());
    for enabled in [false, true] {
        let items = Ui::items(&state);
        let choices: Vec<_> = items
            .iter()
            .flat_map(MenuItem::actions)
            .filter(|item| item.0 == Command::CompactApi)
            .copied()
            .collect();
        assert_eq!(
            choices,
            [(Command::CompactApi, "Show API in Compact", enabled)]
        );
        assert_eq!(View::new(&state).compact_api, enabled);
        assert_eq!(state.prefs.account, None);
        assert_eq!(state.prefs.history, None);
        choose(&mut state, Command::CompactApi);
    }
    assert_eq!(state.prefs, Preferences::default());
}

#[test]
fn widget_scale_submenu_has_one_check_and_can_reset_without_a_renderer() {
    use crate::app::WidgetScale;

    let mut state = failed(Preferences::default());
    for scale in WidgetScale::ALL {
        choose(&mut state, Command::Scale(scale));
        let menu = Ui::items(&state);
        let options = menu
            .iter()
            .find_map(|entry| match entry {
                MenuItem::Submenu("&Widget scale", options) => Some(options),
                _ => None,
            })
            .unwrap();
        assert_eq!(options.len(), 5);
        for (&(command, label, checked), choice) in options.iter().zip(WidgetScale::ALL) {
            assert_eq!(command, Command::Scale(choice));
            assert_eq!(label.replace('&', ""), format!("{}%", choice as u8));
            assert_eq!(checked, choice == scale);
        }
    }
    choose(&mut state, Command::Scale(WidgetScale::Percent100));
    assert_eq!(state.prefs, Preferences::default());
}

#[test]
fn tray_offers_each_applicable_command_without_bypassing_confirmation() {
    use Command::*;

    let disconnected = failed(Preferences::default());
    let available = commands(&disconnected);
    for action in [
        Open,
        Connect,
        EnableHistory,
        Hybrid,
        TrayOnly,
        Quiet,
        Lock,
        Reset,
        Startup(Enable),
        Exit,
    ] {
        assert!(available.contains(&action));
    }
    let connected = failed(Preferences {
        account: Some(BINDING),
        history: Some(ROOT),
        ..Default::default()
    });
    let available = commands(&connected);
    for action in [
        Open,
        Refresh,
        Disconnect,
        DisableHistory,
        Startup(Enable),
        Exit,
    ] {
        assert!(available.contains(&action));
    }
    for action in [
        Connect,
        Grant,
        GrantHistory,
        ConfirmRemoval,
        EnableHistory,
        SignIn,
    ] {
        assert!(!available.contains(&action));
    }
}

fn startup_items(state: &AppState) -> Vec<(Command, &'static str, bool)> {
    Ui::items(state)
        .iter()
        .flat_map(MenuItem::actions)
        .copied()
        .filter(|(cmd, ..)| matches!(cmd, Command::Startup(_) | Command::RetryStartup(_)))
        .collect()
}

#[test]
fn tray_startup_uses_windows_state_even_when_the_saved_choice_disagrees() {
    use Registration::*;

    for (actual, action, label) in [
        (Absent, Enable, "Start with Windows"),
        (Enabled, Disable, "Start with Windows"),
        (Disabled, Check, "Recheck startup (disabled by Windows)"),
        (Blocked, Check, "Recheck startup (blocked by Windows)"),
        (Foreign, Check, "Recheck startup (entry in use)"),
        (Unreadable, Check, "Recheck startup (unavailable)"),
    ] {
        let prefs = Preferences {
            startup: actual != Enabled,
            ..Default::default()
        };
        let mut state = AppState::default();
        complete(&mut state, Outcome::Read(Ok(prefs), actual));
        let expected = [(Command::Startup(action), label, actual == Enabled)];
        assert_eq!(startup_items(&state), expected);
        state.update(Event::DrawingFailed(true), &[]);
        assert_eq!(startup_items(&state), expected);
        choose(&mut state, expected[0].0);
        assert_eq!(state.pending(), Some(Operation::Startup(action)));
        assert!(startup_items(&state).is_empty());
    }
}

#[test]
fn tray_startup_retry_keeps_the_check_until_a_verified_result() {
    use Registration::*;
    use StartupResult::*;

    let mut state = AppState::default();
    complete(
        &mut state,
        Outcome::Read(Ok(Preferences::default()), Enabled),
    );
    state.update(Event::DrawingFailed(true), &[]);
    choose(&mut state, Command::Startup(Disable));
    complete(&mut state, Outcome::Startup(Denied(Enabled)));

    let retry = Command::RetryStartup(Disable);
    let recheck = Command::Startup(Check);
    assert_eq!(
        startup_items(&state),
        [
            (recheck, "Recheck startup", false),
            (retry, "Start with Windows (retry)", true)
        ]
    );
    assert!(!commands(&state).contains(&Command::RetryPreferences));
    choose(&mut state, retry);
    complete(&mut state, Outcome::Startup(Observed(Disabled)));
    assert_eq!(
        startup_items(&state),
        [(recheck, "Recheck startup (disabled by Windows)", false)]
    );
    choose(&mut state, retry);
    assert!(state.settled());

    choose(&mut state, recheck);
    complete(&mut state, Outcome::Startup(Observed(Enabled)));
    assert!(state.settled());
    assert_eq!(
        startup_items(&state),
        [(Command::Startup(Disable), "Start with Windows", true)]
    );
}

#[test]
fn tray_startup_requires_a_new_observation_after_a_conflict_and_reset() {
    let mut state = failed(Preferences::default());
    choose(&mut state, Command::Startup(Enable));
    complete(&mut state, Outcome::Changed);
    assert!(startup_items(&state).is_empty());
    assert!(commands(&state).contains(&Command::ReloadPreferences));

    choose(&mut state, Command::ReloadPreferences);
    complete(&mut state, Outcome::Reviewed(Err(ReadError::Newer)));
    choose(&mut state, Command::RecoverPreferences);
    complete(&mut state, Outcome::Saved(true));

    let recheck = Command::Startup(Check);
    assert_eq!(
        startup_items(&state),
        [(recheck, "Recheck startup (unavailable)", false)]
    );
    choose(&mut state, recheck);
    complete(
        &mut state,
        Outcome::Startup(StartupResult::Observed(Registration::Enabled)),
    );
    assert_eq!(
        startup_items(&state),
        [(Command::Startup(Disable), "Start with Windows", true)]
    );
    assert!(state.settled());
}

fn location() -> Outcome {
    Outcome::Location(Ok(Location {
        path: PATH.into(),
        binding: BINDING,
    }))
}

fn folder(scope: Digest) -> Outcome {
    Outcome::Folder(Ok(Folder {
        path: PATH.into(),
        scope,
    }))
}

#[test]
fn tray_connection_waits_for_a_verified_folder_and_an_acknowledged_write() {
    let mut state = failed(Preferences::default());
    choose(&mut state, Command::Connect);
    let waiting = question(&state, 1);
    assert_eq!(waiting.answer(&state, 1, true), None);
    assert!(matches!(state.pending(), Some(Operation::Inspect(_))));
    complete(&mut state, location());
    assert_eq!(waiting.answer(&state, 1, true), None);

    let shown = question(&state, 2);
    let body = &shown.current.as_ref().unwrap().body;
    assert!(body.contains(PATH) && body.contains("Local history stays a separate choice"));
    assert!(!View::new(&state).description().contains(PATH));
    state.update(Event::Tick, &[]);
    assert!(shown.current == Question::new(&state));
    assert_eq!(shown.answer(&state, 1, true), None);
    assert_eq!(shown.answer(&state, 2, false), Some(Command::Collapse));
    let grant = shown.answer(&state, 2, true).unwrap();
    assert_eq!(grant, Command::Grant);
    choose(&mut state, grant);
    choose(&mut state, Command::Collapse);
    assert_eq!(shown.answer(&state, 2, true), None);
    assert_eq!(state.prefs.account, Some(BINDING));
    assert_eq!(state.prefs.history, None);
    assert_eq!(state.connection.bound, None);

    complete(&mut state, Outcome::Saved(false));
    assert_eq!(state.connection.bound, None);
    assert!(commands(&state).contains(&Command::RetryPreferences));
    assert_eq!(state.connection.account.next(state.clock.now), None);
    choose(&mut state, Command::RetryPreferences);
    complete(&mut state, Outcome::Saved(true));
    let check = state.connection.account.due(state.clock.now).unwrap();
    assert_eq!(check.action, Action::Refresh);
    state.update(Event::Started(check), &[]);
    state.update(Event::Observed(check, Err(Failure::Transport).into()), &[]);
    assert_eq!(state.connection.account.next(state.clock.now), None);
}

#[test]
fn dismissing_or_replacing_a_preview_invalidates_queued_clicks() {
    let mut state = failed(Preferences::default());
    choose(&mut state, Command::Connect);
    complete(&mut state, location());
    let account = question(&state, 1);

    choose(&mut state, Command::Connect);
    complete(&mut state, location());
    assert_eq!(account.answer(&state, 1, true), None);
    let account = question(&state, 2);
    state
        .connection
        .preview
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .binding
        .cli = [8; 32];
    assert_eq!(account.answer(&state, 2, true), None);

    choose(&mut state, Command::EnableHistory);
    complete(&mut state, folder(ROOT));
    let selected = question(&state, 3);
    let folder = state.history.preview.as_mut().unwrap().as_mut().unwrap();
    folder.scope = [9; 32];
    assert_eq!(selected.answer(&state, 3, true), None);

    let changed = question(&state, 4);
    state
        .history
        .preview
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .path
        .push_str("-other");
    assert_eq!(changed.answer(&state, 4, true), None);
    let cancelled = question(&state, 5);
    let cancel = cancelled.answer(&state, 5, false).unwrap();
    choose(&mut state, cancel);
    assert!(state.connection.preview.is_none() && state.history.preview.is_none());
    assert!(state.pending().is_none());
    assert!(state.prefs.account.is_none() && state.prefs.history.is_none());
}

#[test]
fn only_an_explicit_retry_can_restart_a_failed_inspection() {
    let mut state = failed(Preferences::default());
    choose(&mut state, Command::Connect);
    complete(&mut state, Outcome::Location(Err(Failure::MissingCli)));
    let failed = question(&state, 1);
    assert!(
        failed
            .current
            .as_ref()
            .unwrap()
            .body
            .contains("Codex CLI not found")
    );
    state.update(Event::Tick, &[]);
    assert!(state.pending().is_none());
    assert_eq!(failed.answer(&state, 1, true), Some(Command::Connect));

    choose(&mut state, Command::EnableHistory);
    complete(&mut state, Outcome::Folder(Err(HistoryError::ScopeChanged)));
    let retry = question(&state, 2);
    assert_eq!(retry.answer(&state, 2, true), Some(Command::EnableHistory));
    assert!(state.pending().is_none());
    choose(&mut state, Command::EnableHistory);
    complete(
        &mut state,
        Outcome::Folder(Ok(Folder {
            path: "truncated\0suffix".into(),
            scope: ROOT,
        })),
    );
    assert_eq!(question(&state, 3).answer(&state, 3, true), None);
    assert!(state.prefs.history.is_none());
}

#[test]
fn clearing_a_leftover_index_in_the_tray_never_enables_a_source() {
    let mut state = failed(Preferences::default());
    state.update(Event::IndexStatus(Ok(true)), &[]);
    assert!(commands(&state).contains(&Command::DisableHistory));
    choose(&mut state, Command::DisableHistory);
    let expired = question(&state, 1);
    assert!(
        expired
            .current
            .as_ref()
            .unwrap()
            .body
            .contains("Local history stays off")
    );
    state.update(Event::IndexStatus(Ok(false)), &[]);
    assert_eq!(expired.answer(&state, 1, true), None);
    assert!(state.pending().is_none());

    state.update(Event::IndexStatus(Ok(true)), &[]);
    choose(&mut state, Command::DisableHistory);
    let action = question(&state, 2).answer(&state, 2, true).unwrap();
    choose(&mut state, action);
    assert!(state.prefs.history.is_none() && state.prefs.account.is_none());
    assert!(state.history.plan().is_none());
    assert!(matches!(state.pending(), Some(Operation::Save(p)) if p.pending_cleanup));
}

#[test]
fn local_index_requires_independent_consent_and_explicit_clear() {
    let mut state = failed(Preferences::default());
    choose(&mut state, Command::EnableHistory);
    assert!(matches!(state.pending(), Some(Operation::Folder(_))));
    complete(&mut state, folder(ROOT));
    let history = question(&state, 1);
    let body = &history.current.as_ref().unwrap().body;
    for disclosure in [
        PATH,
        "all accounts",
        "35 days",
        "not encrypted",
        "no prompts",
    ] {
        assert!(body.contains(disclosure));
    }
    assert!(!tip(&state).contains(PATH));
    assert!(!View::new(&state).description().contains(PATH));

    let grant = history.answer(&state, 1, true).unwrap();
    choose(&mut state, grant);
    choose(&mut state, Command::Collapse);
    assert!(state.history.plan().is_none());
    complete(&mut state, Outcome::Saved(true));
    assert_eq!(state.history.plan().unwrap().scope, ROOT);
    assert!(state.connection.bound.is_none());

    choose(&mut state, Command::DisableHistory);
    let clear = question(&state, 2);
    assert!(
        clear
            .current
            .as_ref()
            .unwrap()
            .body
            .contains("Codex files and your account stay unchanged")
    );
    let cancel = clear.answer(&state, 2, false).unwrap();
    choose(&mut state, cancel);
    assert_eq!(state.history.plan().unwrap().scope, ROOT);
    assert!(state.pending().is_none());

    choose(&mut state, Command::DisableHistory);
    let clear = question(&state, 3);
    assert_eq!(clear.answer(&state, 2, true), None);
    let remove = clear.answer(&state, 3, true).unwrap();
    assert_eq!(remove, Command::ConfirmRemoval);
    choose(&mut state, remove);
    choose(&mut state, Command::Collapse);
    assert!(state.history.plan().is_none());
    assert!(matches!(state.pending(), Some(Operation::Save(p)) if p.pending_cleanup));
    complete(&mut state, Outcome::Saved(true));
    assert_eq!(state.pending(), Some(Operation::ClearIndex));
    complete(&mut state, Outcome::Cleared(false));
    assert!(state.history.cleanup_failed && state.prefs.pending_cleanup);
    assert!(commands(&state).contains(&Command::RetryCleanup));
    choose(&mut state, Command::RetryCleanup);
    complete(&mut state, Outcome::Cleared(true));
    complete(&mut state, Outcome::Saved(true));
    assert!(state.settled() && state.may_enable_history());
}

#[test]
fn changing_the_history_root_discloses_the_rebuild_before_removal() {
    let mut state = failed(Preferences {
        history: Some(ROOT),
        history_paused: true,
        ..Default::default()
    });
    let target = [4; 32];
    choose(&mut state, Command::EnableHistory);
    complete(&mut state, folder(target));

    let shown = question(&state, 1);
    let disclosure = shown.current.as_ref().unwrap();
    assert!(
        disclosure
            .body
            .contains("removes the previous index and key")
    );
    assert_eq!(
        disclosure.action.as_ref().unwrap().1,
        "Clear and rebuild index"
    );
    let grant = shown.answer(&state, 1, true).unwrap();
    choose(&mut state, grant);
    assert!(state.history.plan().is_none());
    assert_eq!(
        state.pending(),
        Some(Operation::Rebuild {
            previous: ROOT,
            next: target
        })
    );
    complete(&mut state, Outcome::Rebuilt(Ok(())));
    assert!(state.history.plan().is_none());
    complete(&mut state, Outcome::Saved(true));
    assert_eq!(state.history.plan().unwrap().scope, target);
}

#[test]
fn interruption_rejects_both_a_late_choice_and_a_late_folder_result() {
    for observation in [
        Desktop {
            locked: true,
            ..Default::default()
        },
        Desktop {
            fullscreen: true,
            ..Default::default()
        },
        Desktop {
            presenting: true,
            ..Default::default()
        },
        Desktop {
            suspended: true,
            ..Default::default()
        },
        Desktop::default(),
    ] {
        let interrupt = || Event::Desktop {
            observation,
            external_change: true,
        };
        let mut state = failed(Preferences::default());
        choose(&mut state, Command::EnableHistory);
        complete(&mut state, folder(ROOT));
        let shown = question(&state, 1);
        state.update(interrupt(), &[]);
        assert_eq!(shown.answer(&state, 1, true), None);
        assert!(Question::new(&state).is_none());
        assert!(state.history.preview.is_none());
        assert!(state.pending().is_none());

        let mut state = failed(Preferences::default());
        choose(&mut state, Command::Connect);
        state.update(Event::Accepted(state.pending().unwrap()), &[]);
        state.update(interrupt(), &[]);
        state.update(Event::Completed(location()), &[]);
        assert!(state.connection.preview.is_none());
        assert!(Question::new(&state).is_none());
    }
}

#[test]
fn recovery_does_not_schedule_hidden_reads_or_automatic_sign_in() {
    let mut state = failed(Preferences {
        account: Some(BINDING),
        ..Default::default()
    });
    assert_eq!(state.connection.account.next(state.clock.now), None);
    assert_eq!(state.label_tick(), None);
    choose(&mut state, Command::Refresh);
    let request = state.connection.account.due(state.clock.now).unwrap();
    assert_eq!(request.action, Action::Refresh);
    state.update(Event::Started(request), &[]);
    let signed_out = AccountSnapshot {
        kind: AccountKind::SignedOut,
        plan: None,
        identity: Default::default(),
        limits: Err(Failure::UnsupportedProvider),
        activity: None,
    };
    state.update(Event::Observed(request, Ok(signed_out).into()), &[]);
    assert!(state.connection.signed_out());
    assert!(tip(&state).contains("Sign in"));
    assert_eq!(state.connection.account.next(state.clock.now), None);
    assert!(Question::new(&state).is_none());
    assert!(commands(&state).contains(&Command::SignIn));
    let review = Recovery {
        revision: 3,
        current: Question::confirmation(&state, Command::SignIn),
    };
    assert_eq!(review.answer(&state, 3, true), Some(Command::SignIn));
    assert_eq!(review.answer(&state, 2, true), None);
    choose(&mut state, Command::SignIn);
    assert_eq!(review.answer(&state, 3, true), None);
    assert!(tip(&state).contains("Preparing"));
    assert!(commands(&state).contains(&Command::CancelSignIn));
    assert!(!commands(&state).contains(&Command::SignIn));
    let login = state.connection.account.due(state.clock.now).unwrap();
    assert_eq!(login.action, Action::SignIn);
    state.update(Event::Started(login), &[]);
    assert_eq!(review.answer(&state, 3, true), None);
    assert!(commands(&state).contains(&Command::CancelSignIn));
    choose(&mut state, Command::CancelSignIn);
    assert!(state.connection.account.active().is_none());

    let mut state = failed(Preferences {
        account: Some(BINDING),
        ..Default::default()
    });
    choose(&mut state, Command::Open);
    assert_eq!(state.connection.account.next(state.clock.now), None);
    state.update(Event::DrawingFailed(false), &[]);
    assert_eq!(
        state.connection.account.next(state.clock.now),
        Some(Duration::ZERO)
    );
    let started = state.connection.account.due(state.clock.now).unwrap();
    state.update(Event::Started(started), &[]);
    state.update(Event::DrawingFailed(true), &[]);
    assert!(state.connection.account.active().is_none());
    assert_eq!(state.connection.account.next(state.clock.now), None);
}

#[test]
fn replacing_settings_requires_a_current_explicit_confirmation() {
    for failed in [false, true] {
        for error in [ReadError::Invalid, ReadError::Newer] {
            let mut state = AppState::default();
            complete(&mut state, Outcome::Read(Err(error), Registration::Absent));
            state.update(Event::DrawingFailed(failed), &[]);

            let command = Command::RecoverPreferences;
            let prompt = Recovery {
                revision: 7,
                current: Question::confirmation(&state, command),
            };
            assert!(Question::new(&state).is_none());
            assert_eq!(prompt.answer(&state, 7, true), Some(command));
            assert_eq!(prompt.answer(&state, 7, false), Some(Command::Collapse));
            assert_eq!(prompt.answer(&state, 6, true), None);
            assert!(state.pending().is_none());

            state.update(
                Event::Desktop {
                    observation: Desktop {
                        locked: true,
                        ..Default::default()
                    },
                    external_change: false,
                },
                &[],
            );
            assert_eq!(prompt.answer(&state, 7, true), None);
            choose(&mut state, command);
            assert_eq!(state.persistence.problem, Some(Problem::Read(error)));
            assert!(state.pending().is_none());
        }
    }
}

#[test]
fn reload_discloses_the_actual_effects_and_never_uses_an_old_answer() {
    for outage in [false, true] {
        for (access, copy, button) in [
            (SavedAccess::Missing, "No settings file", "Use defaults"),
            (
                SavedAccess::Saved {
                    account: false,
                    history: SavedHistory::Off,
                },
                "Local history will be off",
                "Reload settings",
            ),
            (
                SavedAccess::Saved {
                    account: true,
                    history: SavedHistory::Paused,
                },
                "stay paused",
                "Reload settings",
            ),
            (
                SavedAccess::Saved {
                    account: true,
                    history: SavedHistory::Enabled,
                },
                "across accounts",
                "Reload settings",
            ),
            (
                SavedAccess::Saved {
                    account: false,
                    history: SavedHistory::Cleanup,
                },
                "cannot be undone",
                "Reload and clear",
            ),
        ] {
            let mut state = failed(Preferences::default());
            state.update(Event::DrawingFailed(outage), &[]);
            state.update(Event::Completed(Outcome::Changed), &[]);
            let available = commands(&state);
            assert!(available.contains(&Command::ReloadPreferences));
            for blocked in [
                Command::ConfirmReload,
                Command::RecoverPreferences,
                Command::RetryPreferences,
                Command::Connect,
                Command::EnableHistory,
                Command::Startup(Enable),
                Command::Startup(Check),
                Command::RetryStartup(Enable),
            ] {
                assert!(!available.contains(&blocked));
            }

            choose(&mut state, Command::ReloadPreferences);
            assert_eq!(state.pending(), Some(Operation::Review));
            complete(&mut state, Outcome::Reviewed(Ok(access)));
            let command = Command::ConfirmReload;
            let prompt = Recovery {
                revision: 3,
                current: Question::confirmation(&state, command),
            };
            let question = prompt.current.as_ref().unwrap();
            assert!(question.body.contains(copy));
            assert!(question.body.contains("Unsaved changes"));
            if let SavedAccess::Saved { account, .. } = access {
                assert_eq!(question.body.contains("check your account"), account);
                assert_eq!(question.body.contains("connection will be off"), !account);
            }
            assert_eq!(question.action, Some((command, button.to_owned())));
            assert_eq!(prompt.answer(&state, 2, true), None);
            assert_eq!(prompt.answer(&state, 3, true), Some(command));
            assert_eq!(prompt.answer(&state, 3, false), Some(Command::Collapse));
            assert!(state.pending().is_none());
            assert!(!state.persistence.writable());

            state.update(Event::DismissReload, &[]);
            assert_eq!(prompt.answer(&state, 3, true), None);
            choose(&mut state, command);
            assert!(state.pending().is_none());
            choose(&mut state, Command::ReloadPreferences);
            complete(&mut state, Outcome::Reviewed(Ok(access)));
            state.update(Event::Completed(Outcome::Changed), &[]);
            assert_eq!(prompt.answer(&state, 3, true), None);
            assert!(state.pending().is_none());
        }
    }
}

#[test]
fn interruption_cancels_both_a_pending_reload_and_a_ready_question() {
    for answered in [false, true] {
        let mut state = failed(Preferences::default());
        state.update(Event::Completed(Outcome::Changed), &[]);
        choose(&mut state, Command::ReloadPreferences);
        state.update(Event::Accepted(Operation::Review), &[]);
        let review = || Event::Completed(Outcome::Reviewed(Ok(SavedAccess::Missing)));
        if answered {
            state.update(review(), &[]);
            assert!(Question::confirmation(&state, Command::ConfirmReload).is_some());
        }

        for locked in [true, false] {
            state.update(
                Event::Desktop {
                    observation: Desktop {
                        locked,
                        ..Default::default()
                    },
                    external_change: false,
                },
                &[],
            );
        }
        if !answered {
            state.update(review(), &[]);
        }

        assert!(Question::confirmation(&state, Command::ConfirmReload).is_none());
        choose(&mut state, Command::ConfirmReload);
        assert!(state.settled());
        assert_eq!(state.persistence.problem, Some(Problem::Changed));
        assert!(state.persistence.can_reload());
    }
}

#[test]
fn navigation_retires_an_unfinished_review_and_repeat_input_cannot_replace_it() {
    for leave in [
        Event::Escape,
        Event::Command(Command::Back),
        Event::Command(Command::Collapse),
        Event::Command(Command::Open),
        Event::Command(Command::Quiet),
        Event::DismissReload,
    ] {
        let mut state = failed(Preferences::default());
        state.update(Event::DrawingFailed(false), &[]);
        state.update(Event::Completed(Outcome::Changed), &[]);
        choose(&mut state, Command::Account);
        choose(&mut state, Command::ReloadPreferences);
        state.update(Event::Accepted(Operation::Review), &[]);
        state.update(leave, &[]);
        let review = || Outcome::Reviewed(Ok(SavedAccess::Missing));
        state.update(Event::Completed(review()), &[]);
        assert!(Question::confirmation(&state, Command::ConfirmReload).is_none());
        assert!(state.settled());

        choose(&mut state, Command::ReloadPreferences);
        complete(&mut state, review());
        choose(&mut state, Command::ReloadPreferences);
        assert!(Question::confirmation(&state, Command::ConfirmReload).is_some());
        assert!(state.settled());
    }
}

#[test]
fn a_queued_refresh_cannot_start_a_child_in_a_locked_session() {
    for observation in [
        Desktop {
            locked: true,
            ..Default::default()
        },
        Desktop {
            suspended: true,
            ..Default::default()
        },
    ] {
        let mut state = failed(Preferences {
            account: Some(BINDING),
            ..Default::default()
        });
        choose(&mut state, Command::Refresh);
        assert!(state.connection.account.due(state.clock.now).is_some());

        state.update(
            Event::Desktop {
                observation,
                external_change: false,
            },
            &[],
        );
        assert!(state.connection.account.due(state.clock.now).is_none());

        choose(&mut state, Command::Refresh);
        assert!(state.connection.account.due(state.clock.now).is_none());
        choose(&mut state, Command::Exit);
        assert!(state.exiting);
    }
}

#[test]
fn normal_rendering_and_sample_mode_never_spawn_fallback_consent() {
    let mut state = failed(Preferences::default());
    choose(&mut state, Command::Connect);
    complete(&mut state, location());
    let pending = question(&state, 1);
    state.update(Event::DrawingFailed(false), &[]);
    assert_eq!(pending.answer(&state, 1, true), None);
    assert!(Question::new(&state).is_none());
    assert!(state.connection.preview.is_some());

    let mut sample = AppState::new(Some(Sample::Standard), false);
    sample.update(Event::DrawingFailed(true), &[]);
    choose(&mut sample, Command::Connect);
    choose(&mut sample, Command::EnableHistory);
    assert!(Question::new(&sample).is_none());
    assert!(sample.pending().is_none());
}

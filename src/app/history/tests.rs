use super::*;
use crate::account_fixture::{BINDING, begin, snapshot};
use crate::app::connection::Clock;
use crate::app::preferences::{Operation, Outcome, Registration};
use crate::app::presentation::Desktop;
use crate::app::view::{Block, View};
use crate::app::{Event, Preferences};
use crate::domain::period::Period;
use crate::domain::usage::{Gap, Totals};

const ROOT: Digest = [1; 32];

fn load(prefs: Preferences) -> AppState {
    let mut state = AppState::default();
    state.update(Event::Accepted(Operation::Read), &[]);
    state.update(
        Event::Completed(Outcome::Read(Ok(prefs), Registration::Absent)),
        &[],
    );
    state
}

fn enabled() -> AppState {
    load(Preferences {
        history: Some(ROOT),
        ..Default::default()
    })
}

fn finish(state: &mut AppState, outcome: Outcome) {
    let pending = state.pending().unwrap();
    state.update(Event::Accepted(pending), &[]);
    state.update(Event::Completed(outcome), &[]);
}

fn consent(state: &mut AppState, scope: Digest) {
    state.update(Event::Command(Command::EnableHistory), &[]);
    assert_eq!(state.page, Page::HistoryConsent);
    let path = "PRIVATE_HISTORY_SENTINEL";
    finish(
        state,
        Outcome::Folder(Ok(Folder {
            path: path.into(),
            scope,
        })),
    );

    let preview = View::new(state);
    assert!(
        preview
            .details
            .iter()
            .any(|b| matches!(b, Block::Pair(_, v) if v == path))
    );
    assert!(!preview.description().contains(path));
    assert!(!preview.tray_summary().contains(path));
    assert!(!preview.announcement().is_some_and(|s| s.contains(path)));
    state.update(Event::Command(Command::GrantHistory), &[]);
    assert!(state.history.preview.is_none());
}

fn sample(state: &AppState, sequence: u64) -> Observation {
    sample_with_tokens(state, sequence, 14_600)
}

fn sample_with_tokens(state: &AppState, sequence: u64, tokens: u64) -> Observation {
    let day = state.history.day.unwrap();
    let summary = |period| UsageSnapshot {
        period,
        start: day,
        end: day,
        cutoff_ms: 0,
        totals: Some(Totals {
            tokens,
            priced_tokens: tokens,
            trillionths: Some(46_300_000_000),
            ..Default::default()
        }),
        gaps: vec![],
        indexing: false,
        catalog_date: "2026-12-27",
    };
    Observation {
        ticket: state.history.ticket,
        sequence,
        watching: true,
        summaries: Box::new(Period::ALL.map(summary)),
    }
}

#[test]
fn cancelling_removal_restores_each_opener_in_order() {
    for opener in [Command::Cost, Command::Tokens] {
        let mut state = enabled();
        state.update(Event::UsageObserved(sample(&state, 1)), &[]);
        state.update(Event::Command(opener), &[]);
        state.update(Event::Command(Command::DisableHistory), &[]);
        assert_eq!(state.page, Page::HistoryRemoval);
        assert_eq!(state.focus, Some(Command::Back));

        state.update(Event::Escape, &[]);
        assert_eq!(state.page, Page::Usage);
        assert_eq!(state.focus, Some(Command::DisableHistory));

        state.update(Event::Command(Command::Back), &[]);
        assert_eq!(state.page, Page::Summary);
        assert_eq!(state.focus, Some(opener));
        assert_eq!(state.prefs.history, Some(ROOT));
        assert!(state.pending().is_none());
    }
}

#[test]
fn local_access_requires_its_own_durable_approval() {
    let mut state = load(Preferences::default());
    assert!(state.may_enable_history());
    assert!(state.history.plan().is_none());
    consent(&mut state, ROOT);
    assert!(state.history.plan().is_none());
    finish(&mut state, Outcome::Saved(false));
    assert!(state.history.plan().is_none());
    state.update(Event::Command(Command::RetryPreferences), &[]);
    finish(&mut state, Outcome::Saved(true));
    assert_eq!(state.history.plan().unwrap().scope, ROOT);
    assert!(state.prefs.account.is_none());
    assert!(state.connection.bound.is_none());
    assert!(state.settled());
}

fn connected_with_history() -> AppState {
    let mut state = load(Preferences {
        account: Some(BINDING),
        ..Default::default()
    });
    let request = begin(&mut state);
    state.update(
        Event::Observed(request, Ok(snapshot("workspace")).into()),
        &[],
    );
    assert!(state.history.plan().is_none());
    consent(&mut state, BINDING.home);
    assert!(state.history.plan().is_none());
    finish(&mut state, Outcome::Saved(true));
    state.update(Event::UsageObserved(sample(&state, 1)), &[]);
    assert_eq!(state.history.latest.as_ref().unwrap().sequence, 1);
    state
}

#[test]
fn only_settled_token_growth_moves_the_account_refresh_deadline() {
    let mut state = connected_with_history();
    let reset = state.connection.account.next(state.clock.now).unwrap();
    let seconds = Duration::from_secs;

    // A new sequence can report the same total or partial indexing progress.
    // Neither starts a burst nor extends the quiet interval after real growth.
    for (sequence, at, tokens, indexing, deadline) in [
        (2, 130, 14_600, false, reset),
        (3, 140, 14_601, true, reset),
        (4, 150, 14_601, false, seconds(152)),
        (5, 151, 14_602, false, seconds(153)),
        (6, 152, 14_602, false, seconds(153)),
    ] {
        let mut update = sample_with_tokens(&state, sequence, tokens);
        update.summaries[0].indexing = indexing;
        let mut clock = state.clock.clone();
        clock.now.unix = at as i64;
        clock.now.elapsed = seconds(at);
        state.update_at(Event::UsageObserved(update), &[], clock);

        let wait = state.connection.account.next(state.clock.now).unwrap();
        assert_eq!(seconds(at) + wait, deadline, "sequence {sequence}");
    }
}

#[test]
fn disconnect_preserves_visible_history_and_updates_in_the_same_home() {
    let mut state = connected_with_history();
    let ticket = state.history.plan().unwrap().ticket;
    let update = sample_with_tokens(&state, 2, 14_601);

    state.update(Event::Command(Command::Disconnect), &[]);
    assert!(state.connection.account.snapshot().is_none());
    assert_eq!(state.history.latest.as_ref().unwrap().sequence, 1);
    finish(&mut state, Outcome::Saved(true));
    state.update(Event::UsageObserved(update), &[]);

    assert!(state.connection.bound.is_none());
    assert_eq!(state.connection.account.next(state.clock.now), None);
    assert_eq!(state.history.plan().unwrap().ticket, ticket);
    assert_eq!(state.history.latest.as_ref().unwrap().sequence, 2);
}

#[test]
fn withdrawing_history_keeps_the_account_grant_and_quota() {
    let mut state = connected_with_history();
    let next = state.connection.account.next(state.clock.now);
    let late = sample_with_tokens(&state, 2, 14_601);

    state.update(Event::Command(Command::DisableHistory), &[]);
    state.update(Event::Command(Command::ConfirmRemoval), &[]);
    assert!(state.history.plan().is_none());
    finish(&mut state, Outcome::Saved(true));
    state.update(Event::UsageObserved(late), &[]);

    assert!(state.history.latest.is_none());
    assert_eq!(state.pending(), Some(Operation::ClearIndex));
    assert_eq!(state.connection.bound, Some(BINDING));
    assert_eq!(state.connection.account.next(state.clock.now), next);
    assert_eq!(
        state.connection.account.snapshot(),
        Some(&snapshot("workspace"))
    );
}

#[test]
fn disabled_is_durable_before_deletion_and_failed_cleanup_retries_on_restart() {
    let mut state = enabled();
    let old = sample(&state, 2);
    state.update(Event::UsageObserved(sample(&state, 1)), &[]);
    state.update(Event::Command(Command::ConfirmRemoval), &[]);
    assert!(state.history.latest.is_some());
    state.update(Event::Command(Command::DisableHistory), &[]);
    assert_eq!(state.focus, Some(Command::Back));
    state.update(Event::Escape, &[]);
    assert!(state.history.plan().is_some());

    state.update(Event::Command(Command::DisableHistory), &[]);
    state.update(Event::Command(Command::ConfirmRemoval), &[]);
    state.update(Event::UsageObserved(old), &[]);
    assert!(state.history.plan().is_none());
    assert!(state.history.latest.is_none());
    assert!(matches!(state.pending(), Some(Operation::Save(p)) if p.pending_cleanup));
    finish(&mut state, Outcome::Saved(false));
    assert!(state.pending().is_none());
    state.update(Event::Command(Command::RetryPreferences), &[]);
    finish(&mut state, Outcome::Saved(true));
    assert_eq!(state.pending(), Some(Operation::ClearIndex));
    finish(&mut state, Outcome::Cleared(false));
    assert_eq!(View::new(&state).local.title, "Cleanup incomplete");
    assert!(!state.may_enable_history());

    let mut next = load(state.prefs);
    assert_eq!(next.pending(), Some(Operation::ClearIndex));
    finish(&mut next, Outcome::Cleared(true));
    finish(&mut next, Outcome::Saved(true));
    assert!(next.may_enable_history());
    assert!(next.settled());
}

#[test]
fn a_saved_index_is_removable_without_granting_history_access() {
    let mut state = load(Preferences::default());
    assert!(!state.may_clear_history());
    state.update(Event::IndexStatus(Ok(true)), &[]);
    state.update(Event::Command(Command::Tokens), &[]);
    assert!(state.may_clear_history());
    assert!(state.history.plan().is_none());
    assert!(state.pending().is_none());
    assert!(View::new(&state).details.iter().any(|block| {
        let Block::Button(Command::DisableHistory, label) = block else {
            return false;
        };
        label == "Clear saved history data…"
    }));

    state.update(Event::Command(Command::ConfirmRemoval), &[]);
    assert!(state.pending().is_none());
    state.update(Event::Command(Command::DisableHistory), &[]);
    assert_eq!(state.page, Page::HistoryRemoval);
    state.update(Event::Escape, &[]);
    assert_eq!(state.page, Page::Usage);
    assert!(state.pending().is_none());

    state.update(Event::Command(Command::DisableHistory), &[]);
    state.update(Event::Command(Command::ConfirmRemoval), &[]);
    let Some(Operation::Save(saved)) = state.pending() else {
        panic!("make removal durable first")
    };
    assert!(saved.pending_cleanup && saved.history.is_none());
    state.update(Event::IndexStatus(Ok(true)), &[]);
    assert!(!state.may_clear_history());
    finish(&mut state, Outcome::Saved(true));
    assert_eq!(state.pending(), Some(Operation::ClearIndex));
    finish(&mut state, Outcome::Cleared(true));
    finish(&mut state, Outcome::Saved(true));
    assert!(state.settled());
    assert!(!state.may_clear_history());
    assert!(state.history.plan().is_none());
    assert_eq!(state.prefs.history, None);
}

#[test]
fn a_late_or_incompatible_probe_cannot_authorize_removal_or_reading() {
    let mut connected = enabled();
    connected.update(Event::IndexStatus(Err(HistoryError::NewerIndex)), &[]);
    assert!(connected.history.residual.is_none());
    assert_eq!(connected.history.plan().unwrap().scope, ROOT);

    for error in [HistoryError::NewerIndex, HistoryError::Unavailable] {
        let mut state = load(Preferences::default());
        state.update(Event::IndexStatus(Ok(true)), &[]);
        state.update(Event::Command(Command::DisableHistory), &[]);
        state.update(Event::IndexStatus(Err(error)), &[]);
        assert!(!state.may_clear_history());
        assert!(!state.may_enable_history());
        state.update(Event::Command(Command::ConfirmRemoval), &[]);
        assert!(state.pending().is_none());
        assert!(state.history.plan().is_none());
        state.update(Event::IndexStatus(Ok(false)), &[]);
        assert!(state.may_enable_history());
    }
}

#[test]
fn changed_home_pauses_across_restart_and_new_consent_cannot_mix_indices() {
    let mut state = enabled();
    let ticket = state.history.ticket;
    state.update(
        Event::HistoryFailed(ticket, HistoryError::ScopeChanged),
        &[],
    );
    finish(&mut state, Outcome::Saved(true));
    let mut state = load(state.prefs);
    assert!(state.history.plan().is_none());
    assert_eq!(View::new(&state).local.title, "Confirm history folder");

    consent(&mut state, [2; 32]);
    assert_eq!(
        state.pending(),
        Some(Operation::Rebuild {
            previous: ROOT,
            next: [2; 32]
        })
    );
    assert!(state.history.plan().is_none());
    finish(&mut state, Outcome::Rebuilt(Ok(())));
    assert!(state.history.plan().is_none());
    finish(&mut state, Outcome::Saved(true));
    assert_eq!(state.history.plan().unwrap().scope, [2; 32]);
}

#[test]
fn an_in_flight_rebuild_cannot_carry_removal_consent_to_a_different_folder() {
    let mut state = load(Preferences {
        history: Some(ROOT),
        history_paused: true,
        ..Default::default()
    });
    let next = [2; 32];
    consent(&mut state, next);
    let rebuild = state.pending().unwrap();
    assert_eq!(
        rebuild,
        Operation::Rebuild {
            previous: ROOT,
            next
        }
    );
    state.update(Event::Accepted(rebuild), &[]);

    state.update(Event::Command(Command::DisableHistory), &[]);
    state.update(Event::Completed(Outcome::Rebuilt(Ok(()))), &[]);
    state.update(Event::Command(Command::ConfirmRemoval), &[]);

    assert_eq!(state.prefs.history, Some(next));
    assert!(!state.prefs.pending_cleanup);
    assert_eq!(state.page, Page::Usage);
    finish(&mut state, Outcome::Saved(true));
    assert!(state.may_clear_history());
    state.update(Event::Command(Command::DisableHistory), &[]);
    assert_eq!(state.page, Page::HistoryRemoval);
    assert_eq!(state.focus, Some(Command::Back));
}

#[test]
fn failed_or_interrupted_rebuild_does_not_schedule_a_blind_cleanup() {
    let mut state = enabled();
    let ticket = state.history.ticket;
    state.update(
        Event::HistoryFailed(ticket, HistoryError::RebuildRequired),
        &[],
    );
    consent(&mut state, ROOT);
    assert!(matches!(state.pending(), Some(Operation::Save(p)) if p.history_paused));
    finish(&mut state, Outcome::Saved(true));

    let interrupted = load(state.prefs.clone());
    assert!(interrupted.settled());
    assert!(interrupted.may_enable_history());
    assert!(interrupted.history.plan().is_none());
    assert!(!state.may_enable_history());
    assert!(!state.may_clear_history());

    finish(
        &mut state,
        Outcome::Rebuilt(Err(HistoryError::RebuildRequired)),
    );
    assert!(state.settled());
    assert!(state.may_enable_history());
    assert!(state.may_clear_history());
    assert_eq!(View::new(&state).local.title, "Rebuild incomplete");
    assert_eq!(state.prefs.history, Some(ROOT));
    assert!(state.prefs.history_paused);
}

#[test]
fn delayed_calendar_and_out_of_order_updates_cannot_replace_current_totals() {
    let mut state = enabled();
    let old = sample(&state, 3);
    state.update(Event::UsageObserved(sample(&state, 2)), &[]);
    state.update(Event::UsageObserved(sample(&state, 1)), &[]);
    assert_eq!(state.history.latest.as_ref().unwrap().sequence, 2);
    let mut clock = state.clock.clone();
    clock.now.unix = 86_400;
    state.update_at(Event::Tick, &[], clock);
    assert!(state.history.latest.is_none());
    state.update(Event::UsageObserved(old), &[]);
    assert!(state.history.latest.is_none());
    let last = sample(&state, 4);
    let mut clock = state.clock.clone();
    clock.zone = TimeZone::get("America/New_York").unwrap();
    state.update_at(Event::UsageObserved(last), &[], clock);
    assert!(state.history.latest.is_none());
    assert_eq!(
        state.history_deadline(),
        Some(Duration::from_secs(5 * 3600))
    );
}

#[test]
fn local_midnight_uses_civil_days_including_both_dst_transitions() {
    let mut state = enabled();
    for (stamp, hours) in [("2026-03-08T05:00:00Z", 23), ("2026-11-01T04:00:00Z", 25)] {
        let mut clock = Clock {
            zone: TimeZone::get("America/New_York").unwrap(),
            ..Default::default()
        };
        clock.now.unix = stamp.parse::<Timestamp>().unwrap().as_second();
        state.update_at(Event::Tick, &[], clock);
        assert_eq!(
            state.history_deadline(),
            Some(Duration::from_secs(hours * 3600))
        );
    }
}

#[test]
fn lock_cancels_the_active_query_and_resume_revises_the_calendar() {
    let mut state = enabled();
    let saved = sample(&state, 1);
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
        assert_eq!(state.history.plan().is_none(), locked);
        assert_eq!(state.history_deadline().is_none(), locked);
    }
    state.update(Event::UsageObserved(saved), &[]);
    assert!(state.history.latest.is_none());
}

#[test]
fn unpriced_usage_preserves_tokens_and_never_looks_like_zero_cost() {
    let mut state = enabled();
    let mut data = sample(&state, 1);
    data.summaries[1].totals.as_mut().unwrap().priced_tokens = 1;
    data.summaries[2].gaps.push(Gap::Archive);
    let missing = data.summaries[2].totals.as_mut().unwrap();
    missing.priced_tokens = 0;
    missing.trillionths = None;
    state.update(Event::UsageObserved(data), &[]);
    let today = View::new(&state).usage.unwrap();
    assert_eq!(today.tokens, "14.6K");
    assert_eq!(today.cost, "≈ $0.05");
    assert!(!today.partial);
    state.update(Event::Command(Command::Select(Period::SevenDays)), &[]);
    let week = View::new(&state).usage.unwrap();
    assert!(week.partial && !week.incomplete);
    state.update(Event::Command(Command::Select(Period::ThisMonth)), &[]);
    let month = View::new(&state).usage.unwrap();
    assert!(month.incomplete);
    assert_eq!(month.cost, "—");
}

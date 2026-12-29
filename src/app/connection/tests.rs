use super::*;
use crate::account_fixture::{BINDING, USER, begin, snapshot};
use crate::app::preferences::{Operation, Outcome, Registration};
use crate::app::presentation::Desktop;
use crate::app::view::{Block, View};
use crate::app::{Event, Preferences};
use crate::domain::account::{AccountSnapshot, Credits, Identity, Slot, Window};

const PATH: &str = r"C:\test\private-folder-sentinel";

fn loaded(binding: Option<Binding>) -> AppState {
    let mut state = AppState::default();
    let prefs = Preferences {
        account: binding,
        ..Default::default()
    };
    state.update(Event::Accepted(Operation::Read), &[]);
    state.update(
        Event::Completed(Outcome::Read(Ok(prefs), Registration::Absent)),
        &[],
    );
    state
}

fn inspect(state: &mut AppState) {
    state.update(Event::Command(Command::Connect), &[]);
    let check = state.pending().unwrap();
    assert!(matches!(check, Operation::Inspect(_)));
    state.update(Event::Accepted(check), &[]);
}

fn preview(state: &mut AppState) -> Outcome {
    inspect(state);
    Outcome::Location(Ok(Location {
        path: PATH.into(),
        binding: BINDING,
    }))
}

#[test]
fn the_cli_is_ineligible_until_the_visible_permission_is_durable() {
    let mut state = loaded(None);
    let response = preview(&mut state);
    state.update(Event::Completed(response), &[]);
    let consent = View::new(&state);

    assert_eq!(consent.page, Page::Consent);
    assert!(
        consent
            .details
            .iter()
            .any(|b| matches!(b,Block::Pair(_,name) if name==PATH))
    );
    assert!(!consent.description().contains(PATH));
    assert!(!consent.tray_summary().contains(PATH));
    state.update(Event::Command(Command::Grant), &[]);
    let save = state.pending().unwrap();
    assert!(matches!(save, Operation::Save(_)));
    state.update(Event::Accepted(save), &[]);
    assert_eq!(state.connection.account.next(state.clock.now), None);

    state.update(Event::Completed(Outcome::Saved(false)), &[]);
    assert_eq!(state.connection.account.next(state.clock.now), None);
    state.update(Event::Command(Command::RetryPreferences), &[]);
    state.update(Event::Accepted(state.pending().unwrap()), &[]);
    state.update(Event::Completed(Outcome::Saved(true)), &[]);

    assert_eq!(begin(&mut state).action, Action::Refresh);
    assert_eq!(state.prefs.account, Some(BINDING));
    assert!(state.prefs.history.is_none());
}

#[test]
fn leaving_consent_discards_the_preview_and_rejects_late_answers() {
    let mut state = loaded(None);
    let response = preview(&mut state);
    state.update(Event::Escape, &[]);
    state.update(Event::Completed(response), &[]);
    state.update(Event::Command(Command::Grant), &[]);

    assert!(state.connection.preview.is_none());
    assert_eq!(state.prefs.account, None);
    assert_eq!(state.pending(), None);
}

#[test]
fn a_failed_reinspection_cannot_grant_access_from_the_previous_preview() {
    let mut state = loaded(None);
    let response = preview(&mut state);
    state.update(Event::Completed(response), &[]);
    assert!(matches!(state.connection.preview, Some(Ok(_))));

    inspect(&mut state);
    state.update(Event::Command(Command::Grant), &[]);
    let failed = Outcome::Location(Err(Failure::HomeChanged));
    state.update(Event::Completed(failed), &[]);
    state.update(Event::Command(Command::Grant), &[]);

    assert_eq!(state.page, Page::Consent);
    assert!(state.prefs.account.is_none());
    assert!(state.pending().is_none());
    assert!(state.connection.account.due(state.clock.now).is_none());
}

#[test]
fn disconnect_invalidates_in_flight_data_even_if_a_previous_save_succeeds() {
    let mut state = loaded(Some(BINDING));
    let request = begin(&mut state);
    state.update(Event::Command(Command::Quiet), &[]);
    state.update(Event::Accepted(state.pending().unwrap()), &[]);
    state.update(Event::Command(Command::Disconnect), &[]);
    state.update(Event::Completed(Outcome::Saved(true)), &[]);
    state.update(Event::Observed(request, Ok(snapshot("A")).into()), &[]);

    assert!(state.connection.account.snapshot().is_none());
    assert_eq!(state.connection.bound, None);
    assert_eq!(state.prefs.account, None);
    assert!(matches!(state.pending(),Some(Operation::Save(prefs)) if prefs.account.is_none()));
}

#[test]
fn selected_limit_follows_only_the_confirmed_owner_and_bucket() {
    let mut state = loaded(Some(BINDING));
    let first = begin(&mut state);
    state.update(Event::Observed(first, Ok(snapshot("A")).into()), &[]);
    let view = View::new(&state);
    assert_eq!(view.limits.len(), 1);
    assert_eq!(view.limits[0].remaining, Some(74));
    assert_eq!(view.limits[0].label, "Weekly limit");
    assert_eq!(view.plan.as_deref(), Some("Unfamiliar plan"));
    assert!(!view.description().contains(USER));
    assert_eq!(state.label_tick(), Some(Duration::from_secs(2)));

    state.update(Event::Command(Command::Bucket(1)), &[]);
    assert_eq!(View::new(&state).limits[0].remaining, Some(15));
    for (time, workspace, expected) in [(7, "A", 15), (15, "B", 74)] {
        let now = Now {
            unix: time,
            elapsed: Duration::from_secs(time as u64),
        };
        state.update_at(
            Event::Command(Command::Refresh),
            &[],
            Clock {
                now,
                ..Clock::default()
            },
        );
        let request = begin(&mut state);
        state.update(
            Event::Observed(request, Ok(snapshot(workspace)).into()),
            &[],
        );
        assert_eq!(View::new(&state).limits[0].remaining, Some(expected));
    }
}

fn signed_out() -> AppState {
    let mut state = loaded(Some(BINDING));
    let first = begin(&mut state);
    let reply = AccountSnapshot {
        kind: AccountKind::SignedOut,
        plan: None,
        identity: Identity::default(),
        limits: Err(Failure::UnsupportedProvider),
        activity: None,
    };
    state.update(Event::Observed(first, Ok(reply).into()), &[]);
    state
}

fn queued_retry(state: &mut AppState) -> Request {
    state.update(Event::Command(Command::SignIn), &[]);
    let old = begin(state);
    state.update(Event::Command(Command::CancelSignIn), &[]);

    // The worker still owns the cancelled process until its terminal reply.
    state.update(Event::Command(Command::SignIn), &[]);
    assert_eq!(state.connection.account.active(), None);
    let queued = state.connection.account.due(state.clock.now).unwrap();
    assert_eq!(queued.action, Action::SignIn);
    old
}

#[test]
fn a_queued_sign_in_can_be_cancelled_before_the_worker_is_ready() {
    let mut state = signed_out();
    let old = queued_retry(&mut state);

    state.update(Event::Command(Command::CancelSignIn), &[]);
    state.update(Event::Observed(old, Err(Failure::Cancelled).into()), &[]);

    assert_eq!(state.connection.account.due(state.clock.now), None);
    assert!(state.connection.signed_out());
    assert!(!state.connection.signing_in());
}

#[test]
fn a_queued_sign_in_exposes_cancel_instead_of_another_login() {
    let mut state = signed_out();
    let old = queued_retry(&mut state);

    assert!(state.connection.signing_in());
    let notice = View::new(&state).notice;
    assert_eq!(notice.title, "Preparing sign-in…");
    assert_eq!(
        notice.action,
        Some((Command::CancelSignIn, "Cancel sign-in"))
    );

    state.update(Event::Observed(old, Err(Failure::Cancelled).into()), &[]);
    let current = begin(&mut state);
    assert_eq!(current.action, Action::SignIn);
    assert!(current.id > old.id);
    assert_eq!(View::new(&state).notice.title, "Continue in your browser");
}

#[test]
fn desktop_suppression_discards_a_queued_sign_in_even_when_already_hidden() {
    for observation in [
        Desktop {
            locked: true,
            ..Default::default()
        },
        Desktop {
            suspended: true,
            ..Default::default()
        },
        Desktop {
            presenting: true,
            ..Default::default()
        },
        Desktop {
            fullscreen: true,
            ..Default::default()
        },
    ] {
        for hide in [
            Event::Command(Command::Quiet),
            Event::Command(Command::TrayOnly),
            Event::DrawingFailed(true),
        ] {
            let mut state = signed_out();
            state.update(hide, &[]);
            assert!(!state.widget_visible());
            let old = queued_retry(&mut state);

            state.update(
                Event::Desktop {
                    observation,
                    external_change: false,
                },
                &[],
            );
            state.update(Event::Observed(old, Err(Failure::Cancelled).into()), &[]);
            state.update(Event::Command(Command::SignIn), &[]);

            assert_eq!(
                state.connection.account.due(state.clock.now),
                None,
                "{observation:?}"
            );
            state.update(
                Event::Desktop {
                    observation: Desktop::default(),
                    external_change: false,
                },
                &[],
            );
            assert_eq!(state.connection.account.due(state.clock.now), None);
        }
    }
}

#[test]
fn sign_in_is_explicit_and_never_resurrected_by_a_late_browser_reply() {
    let mut state = signed_out();
    assert_eq!(state.connection.account.next(state.clock.now), None);
    assert!(state.connection.signed_out());
    state.update(Event::Command(Command::SignIn), &[]);
    let login = begin(&mut state);
    assert_eq!(login.action, Action::SignIn);
    assert!(state.connection.signing_in());

    state.update(Event::Command(Command::CancelSignIn), &[]);
    state.update(Event::Observed(login, Ok(snapshot("A")).into()), &[]);
    assert!(state.connection.signed_out());
    assert!(View::new(&state).limits.is_empty());
}

#[test]
fn changed_home_revokes_the_binding_and_never_schedules_a_retry() {
    let mut state = loaded(Some(BINDING));
    let request = begin(&mut state);
    state.update(
        Event::Observed(request, Err(Failure::HomeChanged).into()),
        &[],
    );

    assert!(state.connection.home_changed);
    assert!(state.connection.bound.is_none());
    assert_eq!(state.connection.account.next(state.clock.now), None);
    assert!(matches!(state.pending(),Some(Operation::Save(prefs)) if prefs.account.is_none()));
}

#[test]
fn credit_only_is_distinct_from_no_limits_and_unlimited_is_not_a_percentage() {
    for (balance, unlimited, expected) in [
        (Some("123.450"), false, "123.450"),
        (Some("0"), false, "0"),
        (Some("0"), true, "Unlimited"),
        (None, false, "No limits"),
    ] {
        let mut state = loaded(Some(BINDING));
        let mut data = snapshot("private-workspace");
        let bucket = &mut data.limits.as_mut().unwrap().buckets[1];
        bucket.windows.clear();
        bucket.credits = Some(Credits {
            balance: balance.map(str::to_owned),
            unlimited: Some(unlimited),
            available: balance.map(|_| true),
        });
        let first = begin(&mut state);
        state.update(Event::Observed(first, Ok(data).into()), &[]);
        state.update(Event::Command(Command::Bucket(1)), &[]);

        let view = View::new(&state);
        let fact = if balance.is_some() {
            assert_eq!(view.notice.title, "Credits remaining");
            format!("Credits remaining · {expected}")
        } else {
            "No limits reported".into()
        };
        assert_eq!(view.notice.compact, expected);
        assert!(view.limits.is_empty());
        assert_eq!(state.label_tick(), None);
        for text in [view.description(), view.tray_summary()] {
            assert!(text.contains("other") && text.contains(&fact));
            for absent in [USER, "private-workspace", "%", "percent", "Reset"] {
                assert!(!text.contains(absent));
            }
        }
    }
}

#[test]
fn an_oversized_balance_keeps_its_precision_in_compact_help_and_account() {
    let mut state = loaded(Some(BINDING));
    let mut data = snapshot("A");
    let buckets = &mut data.limits.as_mut().unwrap().buckets;
    buckets.truncate(1);
    buckets[0].windows.clear();
    let amount = format!("0.{}1", "0".repeat(128));
    buckets[0].credits = Some(Credits {
        balance: Some(amount.clone()),
        ..Default::default()
    });
    let first = begin(&mut state);
    state.update(Event::Observed(first, Ok(data).into()), &[]);

    let view = View::new(&state);
    assert_eq!(view.notice.compact, "Details");
    assert!(view.description().contains(&amount));
    let tray = view.tray_summary();
    assert!(tray.contains("Credits · See Account details"));
    assert!(!tray.contains("0."));

    state.update(Event::Command(Command::Account), &[]);
    let details = View::new(&state).details;
    assert!(details.contains(&Block::Pair("Credits remaining".into(), amount)));
}

#[test]
fn matching_durations_keep_their_slots_and_hidden_resets_use_fixed_instants() {
    let mut state = loaded(Some(BINDING));
    let first = begin(&mut state);
    let mut data = snapshot("A");
    let windows = &mut data.limits.as_mut().unwrap().buckets[0].windows;
    windows.push(Window {
        slot: Slot::Secondary,
        remaining: None,
        resets_at: Some(3601),
        ..windows[0]
    });
    state.update(Event::Observed(first, Ok(data).into()), &[]);
    let view = View::new(&state);
    let summary = view.tray_summary();
    assert!(summary.contains("Primary 74% left · Resets in 10m"));
    assert!(summary.contains("Secondary — · Resets in 1h"));
    assert!(
        view.description()
            .contains("Weekly limit · Secondary, unavailable")
    );

    state.update(Event::Command(Command::TrayOnly), &[]);
    let tray = View::new(&state).tray_summary();
    assert_eq!(state.label_tick(), None);
    assert!(tray.contains("Last known"));
    assert!(tray.contains("Jan 1, 1970 · 12:10:01 AM"));
    assert!(!tray.contains("Resets in"));
}

#[test]
fn failed_write_disables_new_inspection_until_retry() {
    let mut state = loaded(None);
    state.update(Event::Command(Command::Lock), &[]);
    state.update(Event::Accepted(state.pending().unwrap()), &[]);
    state.update(Event::Completed(Outcome::Saved(false)), &[]);

    state.update(Event::Command(Command::Connect), &[]);
    assert_eq!(state.page, Page::Summary);
    assert!(!state.may_connect());
    assert!(state.pending().is_none());
    state.update(Event::Command(Command::RetryPreferences), &[]);
    state.update(Event::Accepted(state.pending().unwrap()), &[]);
    state.update(Event::Completed(Outcome::Saved(true)), &[]);

    assert!(state.may_connect());
}

#[test]
fn only_known_service_restrictions_are_announced_as_limits() {
    for (reason, expected) in [
        ("future_status", None),
        ("rate_limit_reached", Some("Limit reached")),
        (
            "workspace_owner_credits_depleted",
            Some("Workspace credits depleted"),
        ),
    ] {
        let mut state = loaded(Some(BINDING));
        let request = begin(&mut state);
        let mut data = snapshot("A");
        let bucket = &mut data.limits.as_mut().unwrap().buckets[0];
        bucket.reached_type = Some(reason.into());
        bucket.windows[0].remaining = Some(0);
        state.update(Event::Observed(request, Ok(data).into()), &[]);

        let view = View::new(&state);
        assert_eq!(view.restriction.as_deref(), expected);
        state.clock.now.unix += 61;
        let next = View::new(&state);
        assert_eq!(next.announcement(), view.announcement());
        assert_ne!(next.limits[0].reset, view.limits[0].reset);
    }
}

#[test]
fn long_account_lists_project_one_page_without_losing_any_service_dates() {
    use crate::domain::account::Activity;

    let mut state = loaded(Some(BINDING));
    let first = begin(&mut state);
    let mut data = snapshot("A");
    let buckets = &mut data.limits.as_mut().unwrap().buckets;
    buckets.extend((2..256).map(|id| Bucket {
        id: format!("service-{id}"),
        ..Default::default()
    }));
    data.activity = Some(Ok(Activity {
        daily: Some((0..36_600).map(|i| (format!("date-{i}"), i)).collect()),
        ..Default::default()
    }));
    state.update(Event::Observed(first, Ok(data).into()), &[]);
    state.update(Event::Command(Command::Account), &[]);
    let count = |view: &View| {
        view.details
            .iter()
            .filter(|block| matches!(block, Block::Button(Command::Bucket(_), _)))
            .count()
    };
    assert_eq!(count(&View::new(&state)), BUCKETS_PER_PAGE);

    state.update(Event::Command(Command::BucketPage(31)), &[]);
    assert_eq!(state.focus, Some(Command::Bucket(248)));
    assert_eq!(state.connection.selected().unwrap().id, "codex");
    state.update(Event::Command(Command::Bucket(255)), &[]);
    assert_eq!(state.connection.selected().unwrap().id, "service-255");
    state.update(Event::Arrow(true), &[]);
    assert_eq!(state.connection.bucket_page, 31);
    state.update(Event::Command(Command::BucketPage(usize::MAX)), &[]);
    assert_eq!(state.connection.bucket_page, 31);

    state.update(Event::Command(Command::Activity), &[]);
    let view = View::new(&state);
    assert!(view.details.len() <= DAYS_PER_PAGE + 5);
    let last = 36_599 / DAYS_PER_PAGE;
    state.update(Event::Command(Command::ActivityPage(last)), &[]);
    state.update(Event::Command(Command::ActivityPage(usize::MAX)), &[]);
    let view = View::new(&state);
    assert_eq!(view.page_index, last);
    assert!(view.details.iter().any(|b| {
        matches!(b, Block::Pair(date, total) if date == "date-36599" && total == "36599")
    }));
    assert!(!view.description().contains("date-"));
}

#[test]
fn explicit_accessibility_focus_obeys_desktop_suppression() {
    use crate::app::Effect;

    let mut state = loaded(None);
    let request = || Event::Focus(Command::Open);
    assert_eq!(state.update(request(), &[Command::Open]), Effect::Activate);
    assert!(state.presentation().interactive);
    assert_eq!(state.focus, Some(Command::Account));

    state.update(
        Event::Desktop {
            observation: crate::app::presentation::Desktop {
                locked: true,
                ..Default::default()
            },
            external_change: false,
        },
        &[],
    );

    assert_eq!(state.update(request(), &[Command::Open]), Effect::None);
    assert!(state.focus.is_none());
}

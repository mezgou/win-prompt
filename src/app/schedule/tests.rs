use super::*;
use crate::domain::account::{Activity, Bucket, Identity, Limits, Slot, SpendingLimit, Window};

fn at(seconds: u64) -> Now {
    Now {
        unix: seconds as i64,
        elapsed: Duration::from_secs(seconds),
    }
}

fn connected() -> Account {
    let mut account = Account::default();
    account.visible(true, at(0));
    account.connect(at(0));
    account
}

fn start(account: &mut Account, now: Now) -> Request {
    let request = account.due(now).expect("a request should be due");
    account.started(request, now);
    assert_eq!(account.active(), Some(request));
    request
}

fn snapshot() -> AccountSnapshot {
    AccountSnapshot {
        kind: AccountKind::ChatGpt,
        plan: Some("example".into()),
        identity: Identity {
            user: Some("one".into()),
            workspace: Some("alpha".into()),
        },
        limits: Ok(Limits::default()),
        activity: None,
    }
}

fn window(reset: i64) -> Window {
    Window {
        slot: Slot::Primary,
        remaining: Some(19),
        resets_at: Some(reset),
        duration_mins: Some(300),
    }
}

fn timed(reset: i64) -> AccountSnapshot {
    let mut view = snapshot();
    view.limits.as_mut().unwrap().buckets.push(Bucket {
        id: "codex".into(),
        windows: vec![window(reset)],
        ..Bucket::default()
    });
    view
}

fn status(kind: AccountKind) -> AccountSnapshot {
    AccountSnapshot {
        kind,
        plan: None,
        identity: Identity::default(),
        limits: Err(Failure::UnsupportedProvider),
        activity: None,
    }
}

fn observed(view: AccountSnapshot) -> Account {
    let mut account = connected();
    let request = start(&mut account, at(0));

    assert!(account.finish(request, Ok(view), at(0)));
    account
}

#[test]
fn no_work_until_permission_and_visibility_are_both_present() {
    let mut account = Account::default();
    let now = at(5);

    account.manual(Action::Refresh, now);
    account.local_activity(now);
    assert_eq!(account.suppression(), Some(Suppression::Disconnected));
    assert_eq!(account.next(now), None);

    account.connect(now);
    assert_eq!(account.suppression(), Some(Suppression::Hidden));
    assert_eq!(account.next(now), None);
    account.visible(true, now);
    assert_eq!(account.next(now), Some(Duration::ZERO));
    assert_eq!(account.suppression(), None);
}

#[test]
fn mailbox_peek_does_not_consume_or_duplicate_the_request() {
    let mut account = connected();
    let proposed = account.due(at(0)).unwrap();

    assert_eq!(account.due(at(1)), Some(proposed));
    account.started(
        Request {
            id: proposed.id + 1,
            ..proposed
        },
        at(1),
    );
    assert_eq!(account.active(), None);
    let request = start(&mut account, at(1));
    assert_eq!(request, proposed);
    assert_eq!(account.next(at(900)), None);

    assert!(!account.finish(
        Request {
            action: Action::SignIn,
            ..request
        },
        Ok(snapshot()),
        at(1)
    ));
    assert_eq!(account.active(), Some(request));
    assert!(account.finish(request, Ok(snapshot()), at(2)));
    assert!(!account.finish(request, Err(Failure::HomeChanged), at(3)));
    assert_eq!(account.last_success(), Some(2));
    assert_eq!(account.failure(), None);
}

#[test]
fn discarded_generation_cannot_replace_the_new_binding() {
    let mut account = connected();
    let old = start(&mut account, at(0));

    account.disconnect();
    assert_eq!(account.active(), None);
    assert_eq!(account.snapshot(), None);
    account.connect(at(1));
    let current = start(&mut account, at(1));

    assert!(current.generation > old.generation);
    assert!(current.id > old.id);
    assert!(!account.finish(old, Ok(timed(100)), at(1)));
    assert_eq!(account.active(), Some(current));
    assert_eq!(account.snapshot(), None);
    assert!(account.finish(current, Ok(snapshot()), at(2)));
}

#[test]
fn hide_cancels_a_background_read_and_reveal_reissues_only_one() {
    let mut account = connected();
    let first = start(&mut account, at(0));

    account.visible(false, at(1));
    account.local_activity(at(600));
    assert_eq!(account.next(at(700)), None);
    assert_eq!(account.active(), None);
    account.visible(true, at(701));
    let second = start(&mut account, at(701));

    assert!(second.id > first.id);
    assert!(!account.finish(first, Ok(timed(500)), at(701)));
    assert!(account.finish(second, Ok(snapshot()), at(702)));
    assert_eq!(account.next(at(702)), Some(IDLE));
}

#[test]
fn foreground_changes_do_not_poll_or_replay_missed_intervals() {
    let mut account = observed(snapshot());
    account.visible(true, at(180));
    assert_eq!(account.next(at(180)), Some(Duration::from_secs(720)));

    account.visible(false, at(180));
    account.visible(true, at(181));
    let second = start(&mut account, at(181));
    account.finish(second, Ok(snapshot()), at(182));
    account.visible(false, at(190));
    account.visible(true, at(250));

    assert_eq!(account.next(at(250)), Some(Duration::from_secs(832)));
    let late = start(&mut account, at(18_000));
    account.finish(late, Ok(snapshot()), at(18_001));
    assert_eq!(account.next(at(18_001)), Some(IDLE));
}

#[test]
fn manual_requests_join_a_running_read_and_debounce_for_five_seconds() {
    let mut account = connected();
    let first = start(&mut account, at(0));
    account.manual(Action::Refresh, at(1));
    account.finish(first, Ok(snapshot()), at(2));

    account.manual(Action::Refresh, at(5));
    assert_eq!(account.next(at(5)), Some(Duration::from_secs(897)));
    account.manual(Action::Refresh, at(6));
    let second = start(&mut account, at(6));
    assert_eq!(second.action, Action::Refresh);
    account.finish(second, Ok(snapshot()), at(7));

    account.visible(false, at(8));
    account.manual(Action::Refresh, at(12));
    let tray = start(&mut account, at(12));
    account.finish(tray, Ok(snapshot()), at(13));
    assert_eq!(account.next(at(13)), None);
}

#[test]
fn activity_waits_for_a_quiet_interval_and_never_starves_on_continuous_writes() {
    let mut account = observed(snapshot());
    account.local_activity(at(1));
    account.local_activity(at(2));
    assert_eq!(account.next(at(2)), Some(Duration::from_secs(118)));

    let refresh = start(&mut account, at(120));
    account.finish(refresh, Ok(snapshot()), at(121));
    for second in 300..310 {
        account.local_activity(at(second));
        assert_eq!(account.due(at(second)), None);
    }

    let coalesced = start(&mut account, at(310));
    account.local_activity(at(311));
    account.finish(coalesced, Ok(snapshot()), at(312));
    assert_eq!(account.next(at(312)), Some(Duration::from_secs(118)));
}

#[test]
fn reset_revalidation_is_once_per_timestamp_and_never_refills_a_limit() {
    let mut fresh = timed(30);
    let limits = fresh.limits.as_mut().unwrap();
    limits.buckets.push(Bucket {
        id: "secondary".into(),
        windows: vec![window(30)],
        spend: Some(SpendingLimit {
            cap: Some(Cap::Finite("90.00".into())),
            remaining: Some(80),
            used: None,
            unit: Some("usd".into()),
            resets_at: Some(80),
        }),
        ..Bucket::default()
    });
    let mut account = observed(fresh.clone());

    assert_eq!(account.next(at(29)), Some(Duration::from_secs(1)));
    let check = start(&mut account, at(30));
    assert_eq!(account.snapshot().unwrap(), &fresh);
    account.finish(check, Ok(fresh.clone()), at(32));
    assert_eq!(account.next(at(32)), Some(Duration::from_secs(48)));

    let spend = start(&mut account, at(80));
    account.finish(spend, Ok(fresh.clone()), at(81));
    assert_eq!(account.snapshot().unwrap(), &fresh);
    assert_eq!(account.next(at(81)), Some(IDLE));
    account.visible(false, at(82));
    account.visible(true, at(83));
    assert!(account.due(at(83)).is_none());
}

#[test]
fn passed_resets_with_unknown_ids_cannot_form_an_immediate_refresh_loop() {
    let mut expired = timed(5);
    expired.identity = Identity::default();
    let mut account = connected();
    let initial = start(&mut account, at(10));
    account.finish(initial, Ok(expired.clone()), at(11));

    let revalidation = start(&mut account, at(11));
    account.finish(revalidation, Ok(expired), at(12));

    assert_eq!(account.next(at(12)), Some(IDLE));
    assert_eq!(account.last_success(), Some(12));
}

#[test]
fn a_hidden_or_suspended_widget_handles_clock_jumps_with_one_catch_up() {
    let mut account = observed(timed(60));
    account.visible(false, at(10));
    let resumed = Now {
        unix: 3_600,
        elapsed: Duration::from_secs(12),
    };

    assert_eq!(account.next(resumed), None);
    account.visible(true, resumed);
    let check = start(&mut account, resumed);
    account.finish(check, Ok(timed(60)), resumed);

    assert_eq!(account.next(resumed), Some(IDLE));
    let rewind = Now {
        unix: -3_600,
        elapsed: Duration::from_secs(22),
    };
    assert_eq!(account.next(rewind), Some(Duration::from_secs(890)));
}

#[test]
fn failures_retry_after_one_two_five_then_fifteen_minutes_with_bounded_jitter() {
    let mut account = connected();
    let mut now = at(0);

    for seconds in [60, 120, 300, 900, 900] {
        let request = start(&mut account, now);
        account.finish(request, Err(Failure::Transport), now);

        let wait = account.next(now).unwrap();
        let base = Duration::from_secs(seconds);
        assert!(wait >= base && wait <= base + Duration::from_secs(10));
        assert_eq!(account.retry_deadline(), Some(now.elapsed + wait));

        account.visible(false, now);
        account.visible(true, now);
        account.local_activity(now);
        assert_eq!(account.next(now), Some(wait));
        now.elapsed += wait;
    }

    let retry = start(&mut account, now);
    account.finish(retry, Ok(snapshot()), now);
    assert_eq!(account.retry_deadline(), None);
    assert_eq!(account.next(now), Some(IDLE));
}

#[test]
fn manual_refresh_bypasses_local_delay_but_cannot_shorten_a_server_floor() {
    let mut account = connected();
    let first = start(&mut account, at(0));
    account.finish(first, Err(Failure::Transport), at(1));
    account.manual(Action::Refresh, at(2));
    let explicit = start(&mut account, at(2));
    account.finish(
        explicit,
        AccountRead {
            result: Err(Failure::Service),
            retry_after: Some(Duration::from_secs(600)),
        },
        at(3),
    );

    account.manual(Action::Refresh, at(10));
    let wall_jump = Now {
        unix: 99_999,
        elapsed: Duration::from_secs(10),
    };
    assert_eq!(account.next(wall_jump), Some(Duration::from_secs(593)));
    account.disconnect();
    account.connect(at(50));
    account.manual(Action::Refresh, at(50));
    assert_eq!(account.retry_deadline(), Some(Duration::from_secs(603)));
    assert_eq!(account.due(at(602)), None);
    assert_eq!(start(&mut account, at(603)).action, Action::Refresh);
}

#[test]
fn stale_limits_require_a_freshly_confirmed_user_and_workspace() {
    let mut account = observed(timed(300));
    let mut failed = snapshot();
    failed.plan = Some("different plan".into());
    failed.limits = Err(Failure::Service);
    account.manual(Action::Refresh, at(5));
    let request = start(&mut account, at(5));
    account.finish(request, Ok(failed.clone()), at(6));

    assert!(account.stale());
    assert_eq!(account.last_success(), Some(0));
    assert_eq!(account.failure(), Some(Failure::Service));
    let shown = account.snapshot().unwrap();
    assert_eq!(shown.plan, failed.plan);
    assert_eq!(
        shown.limits.as_ref().unwrap().buckets[0].windows[0].remaining,
        Some(19)
    );

    failed.identity.workspace = None;
    account.manual(Action::Refresh, at(11));
    let unconfirmed = start(&mut account, at(11));
    account.finish(unconfirmed, Ok(failed), at(12));
    assert_eq!(account.last_success(), None);
    assert!(!account.stale());
    assert!(account.snapshot().unwrap().limits.is_err());
}

#[test]
fn a_different_owner_replaces_every_observation_and_advances_generation() {
    for changed in [
        Identity {
            user: Some("two".into()),
            workspace: Some("alpha".into()),
        },
        Identity {
            user: Some("one".into()),
            workspace: Some("beta".into()),
        },
    ] {
        let mut initial = timed(300);
        initial.activity = Some(Ok(Activity::default()));
        let mut account = observed(initial);
        let mut next = snapshot();
        next.identity = changed;
        next.limits = Err(Failure::Transport);
        account.manual(Action::Refresh, at(1));
        let request = start(&mut account, at(1));

        account.finish(request, Ok(next.clone()), at(2));

        assert_eq!(account.snapshot(), Some(&next));
        assert!(!account.stale());
        assert_eq!(account.activity_success(), None);
        account.manual(Action::Refresh, at(6));
        assert!(start(&mut account, at(6)).generation > request.generation);
    }
}

#[test]
fn unverified_read_or_sign_out_clears_all_account_data() {
    let mut account = observed(timed(10));
    account.manual(Action::Refresh, at(1));
    let offline = start(&mut account, at(1));
    account.finish(offline, Err(Failure::TimedOut), at(2));

    assert_eq!(account.snapshot(), None);
    assert_eq!(account.last_success(), None);
    assert!(!account.stale());
    assert_eq!(account.failure(), Some(Failure::TimedOut));
    assert!(account.next(at(10)).is_some_and(|delay| !delay.is_zero()));

    // Sign-out can be the first indication of an expired session, while a
    // quota is visible and the user is waiting for account activity.
    account.manual(Action::Refresh, at(7));
    let recovery = start(&mut account, at(7));
    let mut recovered = timed(10);
    recovered.activity = Some(Ok(Activity::default()));
    assert!(account.finish(recovery, Ok(recovered), at(8)));

    let logout = start(&mut account, at(10));
    account.manual(Action::Activity, at(10));
    let signed_out = status(AccountKind::SignedOut);
    account.finish(logout, Ok(signed_out.clone()), at(11));
    assert_eq!(account.snapshot(), Some(&signed_out));
    assert_eq!(account.activity_success(), None);
    assert!(!account.stale());
    assert_eq!(account.suppression(), Some(Suppression::SignInRequired));
    assert_eq!(account.next(at(10_000)), None);
}

#[test]
fn login_is_explicit_can_outlive_the_widget_and_ignores_late_completion() {
    let mut account = observed(status(AccountKind::SignedOut));
    account.manual(Action::SignIn, at(2));
    let first = start(&mut account, at(2));

    account.visible(false, at(3));
    assert_eq!(account.active(), Some(first));
    account.cancel();
    assert!(!account.finish(first, Ok(snapshot()), at(4)));
    assert_eq!(account.next(at(5)), None);

    account.visible(true, at(10));
    account.manual(Action::SignIn, at(10));
    let second = start(&mut account, at(10));
    assert!(second.id > first.id);
    account.visible(false, at(11));
    account.finish(second, Ok(snapshot()), at(12));
    assert_eq!(account.suppression(), Some(Suppression::Hidden));
    assert_eq!(account.next(at(12)), None);
    account.visible(true, at(13));
    assert_eq!(account.last_success(), Some(12));
    assert_eq!(account.next(at(13)), Some(Duration::from_secs(899)));
}

#[test]
fn activity_has_an_independent_timestamp_failure_and_pending_reason() {
    let mut account = observed(snapshot());
    account.manual(Action::Refresh, at(1));
    let refresh = start(&mut account, at(1));
    account.manual(Action::Activity, at(2));
    account.manual(Action::Activity, at(3));
    account.finish(refresh, Ok(snapshot()), at(4));

    let detail = start(&mut account, at(4));
    assert_eq!(detail.action, Action::Activity);
    let mut with_activity = snapshot();
    with_activity.activity = Some(Ok(Activity::default()));
    account.finish(detail, Ok(with_activity), at(5));
    account.manual(Action::Refresh, at(10));
    let refresh = start(&mut account, at(10));
    account.finish(refresh, Ok(snapshot()), at(11));
    assert_eq!(account.activity_success(), Some(5));
    assert_eq!(account.last_success(), Some(11));

    account.manual(Action::Activity, at(12));
    let detail = start(&mut account, at(12));
    let mut unsupported = snapshot();
    unsupported.activity = Some(Err(Failure::UnsupportedVersion));
    account.finish(detail, Ok(unsupported), at(13));
    assert_eq!(account.activity_success(), None);
    assert_eq!(account.last_success(), Some(13));
    assert_eq!(account.failure(), None);
    assert_eq!(account.next(at(13)), Some(IDLE));
}

#[test]
fn incompatible_profiles_stop_background_work_and_home_changes_require_new_consent() {
    for error in [
        Failure::MissingCli,
        Failure::UnsupportedProvider,
        Failure::UnsupportedVersion,
        Failure::Protocol,
    ] {
        let mut account = connected();
        let request = start(&mut account, at(0));
        account.finish(request, Err(error), at(1));
        assert_eq!(account.suppression(), Some(Suppression::Unsupported));
        assert_eq!(account.next(at(9999)), None);
        account.manual(Action::Refresh, at(2));
        assert!(account.due(at(2)).is_some());
    }

    let mut account = observed(timed(300));
    account.manual(Action::Refresh, at(1));
    let request = start(&mut account, at(1));
    account.finish(request, Err(Failure::HomeChanged), at(2));
    account.manual(Action::Refresh, at(10));

    assert_eq!(account.failure(), Some(Failure::HomeChanged));
    assert_eq!(account.suppression(), Some(Suppression::HomeChanged));
    assert_eq!(account.snapshot(), None);
    assert_eq!(account.next(at(10)), None);
    account.connect(at(11));
    assert_eq!(account.failure(), None);
    assert!(start(&mut account, at(11)).generation > request.generation);
}

#[test]
fn reset_checks_stop_after_an_owner_change_even_if_the_timestamp_repeats() {
    let mut account = observed(timed(30));
    let revalidation = start(&mut account, at(30));
    let mut other = timed(30);
    other.identity.workspace = Some("beta".into());

    account.finish(revalidation, Ok(other.clone()), at(31));

    assert_eq!(account.snapshot(), Some(&other));
    assert_eq!(account.next(at(31)), Some(IDLE));
}

#[test]
fn wall_clock_correction_keeps_new_future_resets_eligible() {
    let mut account = observed(timed(30));
    let jumped = Now {
        unix: 86_400,
        elapsed: Duration::from_secs(30),
    };
    let check = start(&mut account, jumped);
    account.finish(check, Ok(timed(30)), jumped);

    account.manual(Action::Refresh, at(31));
    let corrected = start(&mut account, at(31));
    account.finish(corrected, Ok(timed(50)), at(32));

    assert_eq!(account.next(at(32)), Some(Duration::from_secs(18)));
}

#[test]
fn stale_expired_quota_waits_for_backoff_and_is_never_refilled_locally() {
    let mut account = observed(timed(30));
    let check = start(&mut account, at(30));
    let mut failure = snapshot();
    failure.limits = Err(Failure::Transport);

    account.finish(check, Ok(failure), at(31));

    assert_eq!(account.snapshot(), Some(&timed(30)));
    assert!(account.stale());
    assert_eq!(account.last_success(), Some(0));
    assert!(account.next(at(31)).unwrap() >= Duration::from_secs(60));

    let retried = start(&mut account, at(100));
    account.finish(retried, Ok(timed(30)), at(101));
    assert!(!account.stale());
    assert_eq!(account.next(at(101)), Some(IDLE));
    assert_eq!(account.snapshot(), Some(&timed(30)));
}

#[test]
fn a_scope_conflict_in_one_field_suppresses_every_value_and_pending_action() {
    let mut account = observed(timed(30));
    account.manual(Action::Refresh, at(1));
    let read = start(&mut account, at(1));
    account.manual(Action::Activity, at(2));
    let mut disputed = snapshot();
    disputed.limits = Err(Failure::IdentityChanged);
    disputed.activity = Some(Err(Failure::HomeChanged));

    account.finish(read, Ok(disputed), at(3));

    assert_eq!(account.snapshot(), None);
    assert_eq!(account.last_success(), None);
    assert_eq!(account.activity_success(), None);
    assert_eq!(account.failure(), Some(Failure::HomeChanged));
    assert_eq!(account.suppression(), Some(Suppression::HomeChanged));
    assert_eq!(account.next(at(9999)), None);
}

#[test]
fn an_activity_retry_floor_also_governs_tray_and_reveal_reads() {
    let mut account = observed(snapshot());
    account.manual(Action::Activity, at(1));
    let detail = start(&mut account, at(1));
    let mut response = snapshot();
    response.activity = Some(Err(Failure::Service));

    account.finish(
        detail,
        AccountRead {
            result: Ok(response),
            retry_after: Some(Duration::from_secs(300)),
        },
        at(2),
    );
    account.visible(false, at(3));
    account.manual(Action::Refresh, at(4));

    assert_eq!(account.last_success(), Some(2));
    assert_eq!(account.failure(), None);
    assert_eq!(account.next(at(302)), None);
    assert_eq!(account.retry_deadline(), Some(Duration::from_secs(302)));
    account.visible(true, at(200));
    assert_eq!(account.next(at(200)), Some(Duration::from_secs(102)));
    let refresh = start(&mut account, at(302));
    account.finish(refresh, Ok(snapshot()), at(303));
    assert_eq!(account.retry_deadline(), None);
    assert_eq!(account.next(at(303)), Some(IDLE));
}

#[test]
fn a_failed_login_never_schedules_a_delayed_browser_launch() {
    let mut account = observed(status(AccountKind::SignedOut));
    account.manual(Action::SignIn, at(1));
    let login = start(&mut account, at(1));

    account.finish(
        login,
        AccountRead {
            result: Err(Failure::Service),
            retry_after: Some(Duration::from_secs(30)),
        },
        at(2),
    );
    account.manual(Action::SignIn, at(3));

    assert_eq!(account.suppression(), Some(Suppression::SignInRequired));
    assert_eq!(account.next(at(100)), None);
    account.manual(Action::SignIn, at(101));
    assert_eq!(start(&mut account, at(101)).action, Action::SignIn);
}

#[test]
fn key_and_unsupported_sessions_do_not_poll_or_initiate_sign_in() {
    for kind in [AccountKind::ApiKey, AccountKind::Unsupported] {
        let mut account = observed(status(kind));
        account.manual(Action::Activity, at(1));
        account.manual(Action::SignIn, at(1));
        account.local_activity(at(120));

        assert_eq!(account.suppression(), Some(Suppression::Unsupported));
        assert_eq!(account.next(at(1000)), None);
        account.manual(Action::Refresh, at(1000));
        assert_eq!(start(&mut account, at(1000)).action, Action::Refresh);
    }
}

#[test]
fn hiding_before_mailbox_acceptance_defers_refresh_until_reveal() {
    let mut account = observed(snapshot());
    account.manual(Action::Refresh, at(1));
    let rejected = account.due(at(1)).unwrap();

    account.visible(false, at(2));

    assert_eq!(account.next(at(3)), None);
    account.visible(true, at(4));
    let request = start(&mut account, at(4));
    assert_eq!(request, rejected);
    account.finish(request, Ok(snapshot()), at(5));
    assert_eq!(account.next(at(5)), Some(IDLE));
}

#[test]
fn extreme_reset_timestamps_and_retry_durations_never_wrap() {
    let mut account = observed(timed(i64::MIN));
    let check = start(&mut account, at(0));
    account.finish(check, Ok(timed(i64::MAX)), at(1));
    let rewind = Now {
        unix: i64::MIN,
        elapsed: Duration::from_secs(2),
    };

    assert_eq!(account.next(rewind), Some(Duration::from_secs(899)));
    account.manual(Action::Refresh, rewind);
    let request = start(&mut account, rewind);
    account.finish(
        request,
        AccountRead {
            result: Err(Failure::Service),
            retry_after: Some(Duration::MAX),
        },
        rewind,
    );

    assert_eq!(account.retry_deadline(), Some(Duration::MAX));
    assert_eq!(account.next(at(3)), Some(Duration::MAX - at(3).elapsed));
}

#[test]
fn rapid_focus_changes_do_not_repeatedly_spawn_and_cancel_the_cli() {
    let mut account = connected();
    let mut dispatches = 0;
    for ms in 0..10_000 {
        let now = Now {
            unix: ms / 1_000,
            elapsed: Duration::from_millis(ms as u64),
        };
        account.visible(true, now);
        if account.due(now).is_some() {
            start(&mut account, now);
            dispatches += 1;
        }
        account.visible(false, now);
        assert!(account.active().is_none());
        assert_eq!(account.next(now), None);
    }

    assert_eq!(dispatches, 2);
    account.visible(true, at(10));
    assert!(account.due(at(10)).is_some());
}

#[test]
fn explicit_refresh_can_override_the_cancelled_background_read_delay() {
    let mut account = connected();
    let interrupted = start(&mut account, at(0));

    account.visible(false, at(1));
    account.visible(true, at(2));
    assert_eq!(account.next(at(2)), Some(Duration::from_secs(3)));
    account.manual(Action::Refresh, at(2));
    let current = start(&mut account, at(2));

    assert!(!account.finish(interrupted, Ok(snapshot()), at(3)));
    assert!(account.finish(current, Ok(snapshot()), at(3)));
    assert_eq!(account.retry_deadline(), None);
}

#[test]
fn retry_floors_belong_only_to_the_active_burst() {
    let mut account = connected();
    let first = start(&mut account, at(0));
    account.disconnect();
    account.connect(at(1));
    let current = start(&mut account, at(2));
    let delayed = AccountRead {
        result: Err(Failure::IdentityChanged),
        retry_after: Some(Duration::MAX),
    };

    assert!(!account.finish(first, delayed, at(3)));
    assert_eq!(account.retry_deadline(), None);
    assert_eq!(account.active(), Some(current));
    assert!(account.finish(current, Ok(snapshot()), at(4)));
    assert_eq!(account.next(at(4)), Some(IDLE));
}

#[test]
fn discarded_service_fields_cannot_drop_the_server_delay() {
    for changed in [Failure::IdentityChanged, Failure::HomeChanged] {
        let mut account = observed(timed(90));
        account.manual(Action::Activity, at(1));
        let active = start(&mut account, at(1));
        let mut snapshot = snapshot();
        snapshot.limits = Err(changed);
        snapshot.activity = Some(Err(Failure::Service));
        let delayed = AccountRead {
            result: Ok(snapshot),
            retry_after: Some(Duration::from_secs(600)),
        };

        assert!(account.finish(active, delayed, at(2)));

        assert_eq!(account.snapshot(), None);
        assert_eq!(account.failure(), Some(changed));
        assert_eq!(account.retry_deadline(), Some(at(602).elapsed));
        account.disconnect();
        account.connect(at(3));
        account.manual(Action::Refresh, at(4));
        assert_eq!(account.due(at(601)), None);
        assert_eq!(start(&mut account, at(602)).action, Action::Refresh);
    }
}

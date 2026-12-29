use super::*;
use crate::account_fixture::snapshot;
use crate::app::AppState;
use crate::app::presentation::Form;
use crate::app::view::View;
use crate::domain::account::{AccountSnapshot, Action, Cap, Slot, SpendingLimit, Window};
use crate::domain::period::Period;
use crate::render::Text;

const FRAME: Option<Duration> = Some(Duration::from_millis(16));

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

// Keep one real owner generation across synthetic observations. The frame
// clock is independent so replies can interrupt any displayed sample.
fn reading(state: &mut AppState, reply: AccountSnapshot) -> View {
    state.clock.now.elapsed += Duration::from_secs(5);
    let now = state.clock.now;
    let account = &mut state.connection.account;
    if account.snapshot().is_none() {
        account.connect(now);
        account.visible(true, now);
    }
    account.manual(Action::Refresh, now);
    let request = account.due(now).unwrap();
    account.started(request, now);
    assert!(account.finish(request, Ok(reply), now));
    View::new(state)
}

fn fractions(motion: &Motion, layout: &Layout) -> Vec<f32> {
    layout
        .elements
        .iter()
        .filter_map(|element| match &element.paint {
            Paint::Track(meter, _) | Paint::Ring(meter) => Some(motion.fraction(meter)),
            _ => None,
        })
        .collect()
}

#[test]
fn retargets_only_the_changed_slot_from_its_last_presented_fraction() {
    let mut text = Text::new().unwrap();
    let mut reply = snapshot("workspace");
    let buckets = &mut reply.limits.as_mut().unwrap().buckets;
    buckets.truncate(1);
    let windows = &mut buckets[0].windows;
    windows.push(Window {
        slot: Slot::Secondary,
        remaining: Some(38),
        ..windows[0]
    });

    for form in [Form::Compact, Form::Expanded] {
        let mut view = reading(&mut AppState::default(), reply.clone());
        view.form = form;
        let mut measure = |v: &View| Layout::measure(v, &mut text).unwrap();
        let initial = measure(&view);
        let mut motion = Motion::default();
        view.limits[0].remaining = Some(0);
        let next = measure(&view);
        motion.update_meters(ms(0), &initial, &next);
        motion.sample(ms(0), FRAME, None, None);
        assert_eq!(fractions(&motion, &next), [0.74, 0.38]);
        assert!(!motion.moving());

        motion.sample(ms(80), FRAME, None, None);
        let shown = fractions(&motion, &next);
        assert!(shown[0] > 0.0 && shown[0] < 0.74);
        assert_eq!(shown[1], 0.38);

        // Both limits have the same duration and reset. Even a row reorder
        // and a late reply must preserve the correct starting fraction.
        view.limits.swap(0, 1);
        view.limits[1].remaining = Some(100);
        let reversed = measure(&view);
        motion.update_meters(ms(123), &next, &reversed);
        motion.sample(ms(123), FRAME, None, None);
        assert_eq!(fractions(&motion, &reversed), [0.38, shown[0]]);

        view.period = Period::SevenDays;
        view.limits[1].reset = "Resets in 9m".into();
        view.limits[0].remaining = Some(0);
        let both = measure(&view);
        motion.update_meters(ms(203), &reversed, &both);
        motion.sample(ms(203), FRAME, None, None);
        let mid = fractions(&motion, &both);
        assert_eq!(mid[0], 0.38);
        assert!(mid[1] > shown[0] && mid[1] < 1.0);
        motion.update_meters(ms(220), &both, &both);
        motion.sample(ms(283), FRAME, None, None);
        let mid = fractions(&motion, &both);
        assert!(mid[0] > 0.0 && mid[0] < 0.38);
        assert_eq!(mid[1], 1.0);
        assert!(motion.delay(ms(283)).is_some());
        motion.sample(ms(363), FRAME, None, None);
        assert_eq!(fractions(&motion, &both), [0.0, 1.0]);
        assert_eq!(motion.delay(ms(363)), None);
    }
}

#[test]
fn uncertain_or_replaced_windows_retire_the_displayed_fill() {
    let mut text = Text::new().unwrap();
    for change in [
        "reset",
        "expired",
        "other reset unconfirmed",
        "unknown reset",
        "unavailable",
        "removed",
        "slot",
        "bucket",
        "anonymous bucket",
        "user",
        "workspace",
        "unknown owner",
        "stale",
        "motion off",
    ] {
        let mut state = AppState::default();
        state.desktop.desktop = true;
        let mut reply = snapshot("workspace");
        reply.limits.as_mut().unwrap().buckets.truncate(1);
        let mut measure = |v: &View| Layout::measure(v, &mut text).unwrap();
        let old = measure(&reading(&mut state, reply.clone()));
        reply.limits.as_mut().unwrap().buckets[0].windows[0].remaining = Some(0);
        let next = measure(&reading(&mut state, reply.clone()));
        let mut motion = Motion::default();
        motion.update_meters(ms(0), &old, &next);
        motion.sample(ms(32), FRAME, None, None);
        assert!(motion.delay(ms(32)).is_some());

        let bucket = &mut reply.limits.as_mut().unwrap().buckets[0];
        let window = &mut bucket.windows[0];
        window.remaining = Some(100);
        match change {
            "reset" => window.resets_at = Some(602),
            "expired" => state.clock.now.unix = 601,
            "other reset unconfirmed" => bucket.windows.push(Window {
                slot: Slot::Secondary,
                duration_mins: Some(300),
                remaining: Some(10),
                resets_at: Some(0),
            }),
            "unknown reset" => window.resets_at = None,
            "unavailable" => window.remaining = None,
            "removed" => bucket.windows.clear(),
            "slot" => window.slot = Slot::Secondary,
            "bucket" => bucket.id = "replacement".into(),
            "anonymous bucket" => bucket.id.clear(),
            "user" => reply.identity.user = Some("replacement".into()),
            "workspace" => reply.identity.workspace = Some("replacement".into()),
            "unknown owner" => reply.identity.workspace = None,
            "stale" => reply.limits = Err(crate::domain::account::Failure::Transport),
            "motion off" => {}
            _ => unreachable!(),
        }
        let view = reading(&mut state, reply);
        if matches!(
            change,
            "unknown owner" | "anonymous bucket" | "unknown reset"
        ) {
            assert!(view.limits[0].window.is_none());
        }
        let replaced = measure(&view);
        motion.update_meters(ms(40), &next, &replaced);
        let interval = if change == "motion off" { None } else { FRAME };
        motion.sample(ms(40), interval, None, None);
        assert_eq!(
            fractions(&motion, &replaced),
            fractions(&Motion::default(), &replaced),
            "{change}"
        );
        assert_eq!(motion.delay(ms(40)), None, "{change}");
    }
}

#[test]
fn a_finite_spending_meter_cannot_inherit_a_quota_or_a_different_cap() {
    let mut state = AppState::default();
    let mut reply = snapshot("workspace");
    let quota = reading(&mut state, reply.clone());
    let bucket = &mut reply.limits.as_mut().unwrap().buckets[0];
    bucket.windows.clear();
    bucket.spend = Some(SpendingLimit {
        used: None,
        cap: Some(Cap::Finite("10".into())),
        unit: Some("usd".into()),
        remaining: Some(74),
        resets_at: Some(601),
    });
    let spend = reading(&mut state, reply.clone());
    let id = &spend.limits[0].window;
    assert!(id.is_some() && id != &quota.limits[0].window);
    let change = |reply: &mut AccountSnapshot, cap: &str| {
        let spend = reply.limits.as_mut().unwrap().buckets[0]
            .spend
            .as_mut()
            .unwrap();
        spend.remaining = Some(20);
        spend.cap = Some(Cap::Finite(cap.into()));
    };
    change(&mut reply, "10");
    assert!(id == &reading(&mut state, reply.clone()).limits[0].window);
    change(&mut reply, "20");
    assert!(id != &reading(&mut state, reply).limits[0].window);
}

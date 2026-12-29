//! Derive countdown labels from reset instants. A tick cannot refill a meter.

use std::rc::Rc;
use std::time::Duration;

use jiff::Timestamp;

use super::{AppState, Block, Form, Limit, Page, View};
use crate::app::connection::Clock;
use crate::domain::account::{Bucket, Cap, Slot, SpendingLimit, Window};

/// The generation changes on a new binding, user or workspace. The scene
/// never needs a copy of the account or workspace identifiers.
#[derive(Eq, PartialEq)]
pub(crate) struct QuotaWindow {
    generation: u64,
    bucket: String,
    slot: MeterSlot,
    resets_at: i64,
}

#[derive(Eq, PartialEq)]
enum MeterSlot {
    Quota {
        slot: Slot,
        duration_mins: Option<u64>,
    },
    Spending {
        cap: String,
        unit: String,
    },
}

pub(super) fn when(clock: &Clock, unix: i64, exact: bool) -> Option<String> {
    let at = Timestamp::from_second(unix).ok()?;
    let zone = &clock.zone;
    let date = zone.to_datetime(at);
    let today = zone
        .to_datetime(Timestamp::from_second(clock.now.unix).ok()?)
        .date();
    let pattern = match (exact, date.date() == today) {
        (true, _) => "%b %-d, %Y · %-I:%M:%S %p",
        (false, true) => "%-I:%M %p",
        (false, false) => "%b %-d, %Y · %-I:%M %p",
    };
    let mut label = date.strftime(pattern).to_string();
    if zone.is_unknown() {
        label.push_str(" UTC");
    }
    Some(label)
}

fn labels(window: &Window, windows: &[Window]) -> (String, String) {
    let slot = match window.slot {
        Slot::Primary => "Primary",
        Slot::Secondary => "Secondary",
    };
    let (label, short) = match window.duration_mins {
        Some(10_080) => ("Weekly limit".into(), "Week".into()),
        Some(n) if n > 0 && n.is_multiple_of(60) => {
            (format!("{}-hour limit", n / 60), format!("{}h", n / 60))
        }
        Some(n) if n > 0 => (format!("{n}-minute limit"), format!("{n}m")),
        _ => return (format!("{slot} limit"), slot.into()),
    };
    // Two different service slots can have the same duration.
    if matches!(windows, [a, b] if a.duration_mins == b.duration_mins) {
        (format!("{label} · {slot}"), slot.into())
    } else {
        (label, short)
    }
}

fn duration(seconds: i64) -> String {
    let (a, b, unit, other) = match seconds {
        86_400..=i64::MAX => (seconds / 86_400, seconds % 86_400 / 3600, 'd', 'h'),
        3600.. => (seconds / 3600, seconds % 3600 / 60, 'h', 'm'),
        60.. => return format!("{}m", seconds / 60),
        _ => return "under 1m".into(),
    };
    if b == 0 {
        format!("{a}{unit}")
    } else {
        format!("{a}{unit} {b}{other}")
    }
}

fn reset(clock: &Clock, at: Option<i64>, checking: bool, exact: bool) -> String {
    let Some(at) = at else {
        return "Reset time unavailable".into();
    };
    let remaining = at.saturating_sub(clock.now.unix);
    if remaining <= 0 {
        return if checking {
            "Checking reset…"
        } else {
            "Reset unconfirmed"
        }
        .into();
    }
    if exact {
        return when(clock, at, true).map_or_else(
            || "Reset time unavailable".into(),
            |s| format!("Resets {s}"),
        );
    }
    format!("Resets in {}", duration(remaining))
}

fn next_label(seconds: i64) -> Option<Duration> {
    let after = match seconds {
        86_400..=i64::MAX => seconds % 3600 + 1,
        60.. => seconds % 60 + 1,
        1.. => seconds,
        _ => return None,
    };
    Some(Duration::from_secs(after as u64))
}

impl AppState {
    pub(crate) fn label_tick(&self) -> Option<Duration> {
        if !self.widget_visible() || self.page != Page::Summary || self.connection.account.stale() {
            return None;
        }
        let bucket = self.connection.selected()?;
        let due = |time: i64| next_label(time.saturating_sub(self.clock.now.unix));
        if bucket.windows.is_empty() {
            let spend = bucket.spend.as_ref()?;
            if !matches!(spend.cap, Some(Cap::Finite(_))) {
                return None;
            }
            return due(spend.resets_at?);
        }
        bucket
            .windows
            .iter()
            .filter_map(|w| due(w.resets_at?))
            .min()
    }
}

pub(super) fn name(bucket: &Bucket) -> &str {
    bucket.name.as_deref().unwrap_or(&bucket.id)
}

pub(super) fn credits(bucket: &Bucket) -> Option<(&'static str, &str)> {
    let credits = bucket.credits.as_ref()?;
    let value = if credits.unlimited == Some(true) {
        "Unlimited"
    } else if let Some(balance) = &credits.balance {
        balance
    } else {
        return credits
            .available
            .map(|a| ("Credits", if a { "Available" } else { "Unavailable" }));
    };
    Some(("Credits remaining", value))
}

fn units(amount: &str, unit: Option<&str>) -> String {
    match unit {
        Some("usd") => format!("\u{24}{amount}"),
        Some("credit") => format!("{amount} credits"),
        Some(other) => format!("{amount} {other}"),
        None => format!("{amount} (unknown units)"),
    }
}

fn spending(details: &mut Vec<Block>, spend: &SpendingLimit) {
    let unit = spend.unit.as_deref();
    if let Some(used) = &spend.used {
        details.push(Block::Pair("Used".into(), units(used, unit)));
    }
    match &spend.cap {
        Some(Cap::Finite(amount)) => {
            details.push(Block::Pair("Spending limit".into(), units(amount, unit)));
            if let Some(remaining) = spend.remaining {
                details.push(Block::Pair("Remaining".into(), format!("{remaining}%")));
            }
        }
        Some(Cap::Unlimited) => details.push(Block::Text("No spending cap".into())),
        None => {}
    }
}

impl View {
    pub(super) fn allowance(&mut self, state: &AppState, bucket: &Bucket) {
        let clock = &state.clock;
        let account = &state.connection.account;
        let checking = account.active().is_some();
        let stale = account.stale();
        self.stale = stale;
        // Only a visible summary schedules countdown ticks. Use a fixed
        // instant in the tray while details are open or the widget is hidden.
        let exact = self.form == Form::Hidden || self.page != Page::Summary;
        let verified = !stale
            && !exact
            && !bucket.id.is_empty()
            && account
                .snapshot()
                .is_some_and(|s| s.identity.user.is_some() && s.identity.workspace.is_some());
        let mut push = |label, short, remaining: Option<u8>, at: Option<i64>, slot| {
            let passed = at.is_some_and(|at| at <= clock.now.unix);
            let mut description = reset(clock, at, checking, exact);
            if stale && !passed {
                description = account
                    .last_success()
                    .and_then(|at| when(clock, at, false))
                    .map_or_else(|| "Stale".into(), |text| format!("Last updated {text}"));
            }

            self.stale |= passed;
            let window = at
                .filter(|_| verified && !passed && remaining.is_some())
                .zip(slot)
                .map(|(resets_at, slot)| {
                    Rc::new(QuotaWindow {
                        generation: account.generation(),
                        bucket: bucket.id.clone(),
                        slot,
                        resets_at,
                    })
                });
            self.limits.push(Limit {
                label,
                short,
                remaining,
                reset: description,
                window,
            });
        };

        for window in &bucket.windows {
            let (label, short) = labels(window, &bucket.windows);
            let slot = MeterSlot::Quota {
                slot: window.slot,
                duration_mins: window.duration_mins,
            };
            push(label, short, window.remaining, window.resets_at, Some(slot));
        }
        if bucket.windows.is_empty()
            && let Some(spend) = &bucket.spend
            && let Some(Cap::Finite(cap)) = &spend.cap
        {
            push(
                "Spending limit".into(),
                "Spend".into(),
                spend.remaining,
                spend.resets_at,
                spend.unit.as_ref().map(|unit| MeterSlot::Spending {
                    cap: cap.clone(),
                    unit: unit.clone(),
                }),
            );
        }
        // A failed refresh can replace the notice with a retry action while
        // the verified, same-scope balance is still available as stale data.
        if self.limits.is_empty()
            && let Some((label, value)) = credits(bucket)
        {
            self.balance = Some(format!("{label} · {value}"));
        }
    }

    pub(super) fn allowance_details(&mut self, state: &AppState, bucket: &Bucket) {
        let checking = state.connection.account.active().is_some();
        let exact_reset = |at| reset(&state.clock, at, checking, true);
        for window in &bucket.windows {
            let (label, _) = labels(window, &bucket.windows);
            let value = window
                .remaining
                .map_or_else(|| "—".into(), |n| format!("{n}% remaining"));
            self.details.push(Block::Pair(label, value));
            self.details
                .push(Block::Text(exact_reset(window.resets_at)));
        }
        if let Some(status) = &self.restriction {
            self.details.push(Block::Text(status.clone()));
        }
        if let Some(reached) = &bucket.reached_type {
            self.details
                .push(Block::Pair("Reported restriction".into(), reached.clone()));
        }
        if let Some((label, value)) = credits(bucket) {
            self.details.push(Block::Pair(label.into(), value.into()));
        }
        if let Some(spend) = &bucket.spend {
            spending(&mut self.details, spend);
            if spend.resets_at.is_some() {
                self.details.push(Block::Text(exact_reset(spend.resets_at)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_rounds_down_and_wakes_only_on_a_changed_label() {
        for (seconds, label, wait) in [
            (1, "under 1m", 1),
            (60, "1m", 1),
            (479, "7m", 60),
            (3600, "1h", 1),
            (9780, "2h 43m", 1),
            (86_400, "1d", 1),
            (302_410, "3d 12h", 11),
        ] {
            assert_eq!(duration(seconds), label);
            assert_eq!(next_label(seconds), Some(Duration::from_secs(wait)));
        }
        assert_eq!(next_label(-1), None);
    }

    #[test]
    fn reset_time_does_not_infer_recovery() {
        let clock = Clock::default();
        assert_eq!(reset(&clock, None, false, false), "Reset time unavailable");
        assert_eq!(reset(&clock, Some(0), true, false), "Checking reset…");
        assert_eq!(reset(&clock, Some(0), false, false), "Reset unconfirmed");
        assert_eq!(when(&clock, 0, true).unwrap(), "Jan 1, 1970 · 12:00:00 AM");
        assert_eq!(when(&clock, 0, false).unwrap(), "12:00 AM");
        assert_eq!(when(&clock, i64::MAX, true), None);
    }

    #[test]
    fn service_durations_are_independent_of_plan() {
        for (duration, long, short) in [
            (None, "Secondary limit", "Secondary"),
            (Some(90), "90-minute limit", "90m"),
            (Some(300), "5-hour limit", "5h"),
            (Some(1440), "24-hour limit", "24h"),
            (Some(10080), "Weekly limit", "Week"),
        ] {
            let window = Window {
                slot: Slot::Secondary,
                duration_mins: duration,
                remaining: None,
                resets_at: None,
            };
            assert_eq!(labels(&window, &[window]), (long.into(), short.into()));
        }
    }
}

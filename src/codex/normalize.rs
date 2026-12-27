//! Parse optional measurements independently. Invalid quantities are never treated as zero.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

use super::wire;
use crate::domain::account::{
    AccountKind, AccountSnapshot, Activity, Bucket, Cap, Credits, Failure, Identity, Limits, Slot,
    SpendingLimit, Window,
};

// Limit retained cardinality before building collections. A compact map of empty
// objects can otherwise inflate a single 4 MiB frame into hundreds of MiB.
const MAX_BUCKETS: usize = 256;
const MAX_DAYS: usize = 36_600;
const MAX_FIELD_BYTES: usize = 1024;
const MAX_DATE_BYTES: usize = 64;

pub(super) fn account(value: &RawValue) -> Result<AccountSnapshot, Failure> {
    let read: wire::AccountRead = parse(value)?;
    let kind = match read.account.as_ref().map(|account| account.kind.as_str()) {
        Some("chatgpt") => AccountKind::ChatGpt,
        Some("apiKey") => AccountKind::ApiKey,
        None if read.requires_openai_auth => AccountKind::SignedOut,
        _ => AccountKind::Unsupported,
    };

    let mut snapshot = AccountSnapshot {
        kind,
        plan: None,
        identity: Identity::default(),
        limits: Err(Failure::UnsupportedProvider),
        activity: None,
    };
    if kind == AccountKind::ChatGpt {
        snapshot.plan = read
            .account
            .and_then(|account| account.plan_type)
            .filter(|plan| printable(plan) && plan != "unknown");
        snapshot.identity.user = owner_id(read.user_id)?;
        snapshot.identity.workspace = owner_id(
            read.workspace_routing
                .map(|routing| routing.chatgpt_account_id),
        )?;
    }

    Ok(snapshot)
}

/// Preserve the reported owner even when independent quota fields are damaged.
pub(super) struct Quotas {
    pub(super) workspace: Option<String>,
    pub(super) limits: Result<Limits, Failure>,
}

pub(super) fn limits(value: &RawValue) -> Result<Quotas, Failure> {
    let read: wire::Limits<'_> = parse(value)?;
    let workspace = read
        .account_id
        .map(parse)
        .transpose()
        .map_err(|_| Failure::IdentityChanged)?;

    Ok(Quotas {
        workspace: owner_id(workspace)?,
        limits: quota_fields(read),
    })
}

fn quota_fields(read: wire::Limits<'_>) -> Result<Limits, Failure> {
    let mut buckets = Vec::new();

    if let Some(map) = read.rate_limits_by_limit_id {
        let ById(map) = parse(map)?;
        for (id, value) in map {
            buckets.push(bucket(Some(id), parse(value)?)?);
        }
        // BTreeMap already established lexical order. Preserve that order for other buckets.
        if let Some(index) = buckets.iter().position(|bucket| bucket.id == "codex") {
            buckets[..=index].rotate_right(1);
        }
    } else if let Some(single) = read.rate_limits {
        buckets.push(bucket(None, parse(single)?)?);
    } else if read.rate_limit_reset_credits.is_none() && read.ordinary_usage_allowed.is_none() {
        return Err(Failure::Protocol);
    }

    Ok(Limits {
        buckets,
        ordinary_usage_allowed: optional(read.ordinary_usage_allowed),
        available_resets: optional::<wire::ResetCredits>(read.rate_limit_reset_credits)
            .map(|credits| credits.available_count),
    })
}

fn bucket(key: Option<String>, read: wire::Bucket<'_>) -> Result<Bucket, Failure> {
    let id = label(read.limit_id);
    if read.limit_id.is_some() && (id.is_none() || key.is_some() && key != id) {
        return Err(Failure::Protocol);
    }

    let mut windows: Vec<_> = [
        window(Slot::Primary, read.primary),
        window(Slot::Secondary, read.secondary),
    ]
    .into_iter()
    .flatten()
    .collect();
    windows.sort_by_key(|window| window.duration_mins.unwrap_or(u64::MAX));

    Ok(Bucket {
        id: key.or(id).unwrap_or_default(),
        name: label(read.limit_name),
        windows,
        credits: optional::<wire::Credits<'_>>(read.credits).map(|credits| Credits {
            balance: decimal(credits.balance),
            available: optional(credits.has_credits),
            unlimited: optional(credits.unlimited),
        }),
        spend: optional(read.individual_limit).map(spend),
        spend_control_reached: optional(read.spend_control_reached),
        reached_type: label(read.rate_limit_reached_type),
    })
}

fn window(slot: Slot, value: Option<&RawValue>) -> Option<Window> {
    let read: wire::Window<'_> = optional(value)?;
    let duration_mins = optional::<i64>(read.window_duration_mins)
        .filter(|minutes| *minutes > 0)
        .map(|minutes| minutes as u64);
    let remaining =
        optional::<i32>(read.used_percent).map(|used| (100 - i64::from(used)).clamp(0, 100) as u8);

    Some(Window {
        slot,
        duration_mins,
        remaining,
        resets_at: timestamp(read.resets_at),
    })
}

fn spend(read: wire::Spend<'_>) -> SpendingLimit {
    let cap = match label(read.limit).as_deref() {
        Some("unlimited") => Some(Cap::Unlimited),
        _ => decimal(read.limit).map(Cap::Finite),
    };
    let remaining = if matches!(cap, Some(Cap::Finite(_))) {
        optional::<u8>(read.remaining_percent).filter(|percentage| *percentage <= 100)
    } else {
        None
    };

    SpendingLimit {
        used: decimal(read.used),
        cap,
        unit: match read.unit {
            None => Some("credit".to_owned()),
            supplied => label(supplied),
        },
        remaining,
        resets_at: timestamp(read.resets_at),
    }
}

pub(super) fn activity(value: &RawValue) -> Result<Activity, Failure> {
    let read: wire::Usage<'_> = parse(value)?;
    let summary = read.summary;
    let daily = optional::<Days>(read.daily_usage_buckets).map(|days| days.0);

    Ok(Activity {
        lifetime_tokens: optional(summary.lifetime_tokens),
        peak_daily_tokens: optional(summary.peak_daily_tokens),
        current_streak_days: optional(summary.current_streak_days),
        longest_streak_days: optional(summary.longest_streak_days),
        longest_running_turn_sec: optional(summary.longest_running_turn_sec),
        daily,
    })
}

fn timestamp(value: Option<&RawValue>) -> Option<i64> {
    // Limit instants to Unix epoch through the final full day representable in all time zones.
    optional::<i64>(value).filter(|seconds| (0..=253_402_214_399).contains(seconds))
}

fn decimal(value: Option<&RawValue>) -> Option<String> {
    let amount = label(value)?;
    let unsigned = amount.strip_prefix(['+', '-']).unwrap_or(&amount);
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|digit| digit.is_ascii_digit());
    let valid = match unsigned.split_once('.') {
        Some((integer, fraction)) => digits(integer) && digits(fraction),
        None => digits(unsigned),
    };
    valid.then_some(amount)
}

/// Never truncate or normalize identifiers before comparing owners. A supplied
/// but invalid identifier cannot safely stand for an absent one.
pub(super) fn owner_id(value: Option<String>) -> Result<Option<String>, Failure> {
    if value.as_deref().is_some_and(|id| !printable(id)) {
        return Err(Failure::IdentityChanged);
    }
    Ok(value)
}

fn printable(text: &str) -> bool {
    text.len() <= MAX_FIELD_BYTES
        && !text.trim().is_empty()
        && !text.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{2028}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
}

fn label(value: Option<&RawValue>) -> Option<String> {
    // A JSON escape takes at most six bytes per byte of decoded text.
    if value?.get().len() > 6 * MAX_FIELD_BYTES + 2 {
        return None;
    }
    optional::<String>(value).filter(|label| printable(label))
}

fn optional<'a, T: Deserialize<'a>>(value: Option<&'a RawValue>) -> Option<T> {
    parse(value?).ok()
}

pub(super) fn parse<'a, T: Deserialize<'a>>(value: &'a RawValue) -> Result<T, Failure> {
    serde_json::from_str(value.get()).map_err(|_| Failure::Protocol)
}

#[derive(Default)]
struct ById<'a>(BTreeMap<String, &'a RawValue>);

impl<'de> Deserialize<'de> for ById<'de> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_map(Self::default())
    }
}

impl<'de> Visitor<'de> for ById<'de> {
    type Value = Self;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a bounded map of distinct limit IDs")
    }

    fn visit_map<M: MapAccess<'de>>(mut self, mut map: M) -> Result<Self, M::Error> {
        while let Some(id) = map.next_key::<String>()? {
            if self.0.len() >= MAX_BUCKETS || !printable(&id) {
                return Err(M::Error::custom("invalid limit map"));
            }
            if self.0.insert(id, map.next_value()?).is_some() {
                return Err(M::Error::custom("duplicate limit ID"));
            }
        }
        Ok(self)
    }
}

#[derive(Default)]
struct Days(Vec<(String, u64)>);

impl<'de> Deserialize<'de> for Days {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_seq(Self::default())
    }
}

impl<'de> Visitor<'de> for Days {
    type Value = Self;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a bounded series of daily totals")
    }

    fn visit_seq<S: SeqAccess<'de>>(mut self, mut days: S) -> Result<Self, S::Error> {
        while let Some(day) = days.next_element::<wire::Day>()? {
            if self.0.len() >= MAX_DAYS
                || day.start_date.len() > MAX_DATE_BYTES
                || !printable(&day.start_date)
            {
                return Err(S::Error::custom("invalid daily series"));
            }
            self.0.push((day.start_date, day.tokens));
        }
        Ok(self)
    }
}

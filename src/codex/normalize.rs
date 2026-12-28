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
    let read: wire::AccountRead<'_> = object(value)?;
    let account = match read.account.get() {
        "null" => None,
        _ => Some(object::<wire::Account>(read.account)?),
    };
    let kind = match account.as_ref().map(|account| account.kind.as_str()) {
        Some("chatgpt") => AccountKind::ChatGpt,
        Some("apiKey") => AccountKind::ApiKey,
        None if read.requires_openai_auth => {
            // Sign-in affects other clients. Do not start it on a contradictory owner report.
            if read.user_id.is_some() || read.workspace_routing.is_some() {
                return Err(Failure::Protocol);
            }
            AccountKind::SignedOut
        }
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
        snapshot.plan = account
            .and_then(|account| account.plan_type)
            .filter(|plan| printable(plan) && plan != "unknown");
        snapshot.identity.user = owner_id(read.user_id)?;
        snapshot.identity.workspace = owner_id(
            read.workspace_routing
                .map(object::<wire::Routing>)
                .transpose()?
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
    let read: wire::Limits<'_> = match object(value) {
        Ok(fields) => fields,
        Err(error) if value.get().starts_with('{') => {
            // A duplicate sibling can stop decoding before the owner. Check
            // only the owner on this error path, rejecting an ambiguous ID.
            let scope: wire::QuotaOwner = object(value).map_err(|_| Failure::IdentityChanged)?;
            return Ok(Quotas {
                workspace: owner_id(scope.account_id)?,
                limits: Err(error),
            });
        }
        Err(error) => return Err(error),
    };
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
    let ordinary_usage_allowed = optional(read.ordinary_usage_allowed);
    let available_resets = optional_object::<wire::ResetCredits>(read.rate_limit_reset_credits)
        .and_then(|credits| u64::try_from(credits.available_count).ok());

    if let Some(map) = read.rate_limits_by_limit_id {
        let ById(map) = parse(map)?;
        for (id, value) in map {
            buckets.push(bucket(Some(id), object(value)?)?);
        }
        // BTreeMap already established lexical order. Preserve that order for other buckets.
        if let Some(index) = buckets.iter().position(|bucket| bucket.id == "codex") {
            buckets[..=index].rotate_right(1);
        }
    } else if let Some(single) = read.rate_limits {
        buckets.push(bucket(None, object(single)?)?);
    } else if available_resets.is_none() && ordinary_usage_allowed.is_none() {
        return Err(Failure::Protocol);
    }

    Ok(Limits {
        buckets,
        ordinary_usage_allowed,
        available_resets,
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
        credits: optional_object::<wire::Credits<'_>>(read.credits).map(|credits| Credits {
            balance: decimal(credits.balance),
            available: optional(credits.has_credits),
            unlimited: optional(credits.unlimited),
        }),
        spend: optional_object(read.individual_limit).map(spend),
        spend_control_reached: optional(read.spend_control_reached),
        reached_type: label(read.rate_limit_reached_type),
    })
}

fn window(slot: Slot, value: Option<&RawValue>) -> Option<Window> {
    let read: wire::Window<'_> = optional_object(value)?;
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
    let read: wire::Usage<'_> = object(value)?;
    let summary = optional_object::<wire::Summary<'_>>(read.summary);
    let daily = optional::<Days>(read.daily_usage_buckets).map(|days| days.0);
    if summary.is_none() && daily.is_none() {
        return Err(Failure::Protocol);
    }

    let summary = summary.unwrap_or_default();
    let count = |field| u64::try_from(optional::<i64>(field)?).ok();
    Ok(Activity {
        lifetime_tokens: count(summary.lifetime_tokens),
        peak_daily_tokens: count(summary.peak_daily_tokens),
        current_streak_days: count(summary.current_streak_days),
        longest_streak_days: count(summary.longest_streak_days),
        longest_running_turn_sec: count(summary.longest_running_turn_sec),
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

fn optional_object<'a, T: Deserialize<'a>>(value: Option<&'a RawValue>) -> Option<T> {
    object(value?).ok()
}

/// Serde also accepts positional arrays for a derived struct. Every object in
/// this protocol requires named members. RawValue starts at the first JSON token.
pub(super) fn object<'a, T: Deserialize<'a>>(value: &'a RawValue) -> Result<T, Failure> {
    if !value.get().starts_with('{') {
        return Err(Failure::Protocol);
    }
    parse(value)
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
        while let Some(row) = days.next_element::<&RawValue>()? {
            if self.0.len() >= MAX_DAYS {
                return Err(S::Error::custom("daily series is too long"));
            }

            let day: wire::Day =
                object(row).map_err(|_| S::Error::custom("invalid daily bucket"))?;
            if day.start_date.len() > MAX_DATE_BYTES || !printable(&day.start_date) {
                return Err(S::Error::custom("invalid daily series"));
            }
            let tokens =
                u64::try_from(day.tokens).map_err(|_| S::Error::custom("invalid daily count"))?;
            self.0.push((day.start_date, tokens));
        }
        Ok(self)
    }
}

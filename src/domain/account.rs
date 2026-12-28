//! Memory-only observations. Nothing here is an identity inferred from a display label.
#![forbid(unsafe_code)]

use std::fmt;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Refresh,
    SignIn,
    Activity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    MissingCli,
    UnsupportedVersion,
    HomeChanged,
    UnsupportedProvider,
    Protocol,
    Transport,
    TimedOut,
    Cancelled,
    SignInFailed,
    IdentityChanged,
    Service,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AccountKind {
    ChatGpt,
    ApiKey,
    SignedOut,
    Unsupported,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Identity {
    pub(crate) user: Option<String>,
    pub(crate) workspace: Option<String>,
}

impl Identity {
    /// Unknown ownership never authorizes retaining old observations.
    pub(crate) fn same_scope(&self, other: &Self) -> bool {
        self.user.is_some() && self.workspace.is_some() && self == other
    }
}

/// A server delay applies to the whole burst even if ownership changed and
/// all service data had to be discarded.
#[derive(Debug)]
pub(crate) struct AccountRead {
    pub(crate) result: Result<AccountSnapshot, Failure>,
    pub(crate) retry_after: Option<Duration>,
}

impl From<Result<AccountSnapshot, Failure>> for AccountRead {
    fn from(result: Result<AccountSnapshot, Failure>) -> Self {
        Self {
            result,
            retry_after: None,
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct AccountSnapshot {
    pub(crate) kind: AccountKind,
    pub(crate) plan: Option<String>,
    pub(crate) identity: Identity,
    pub(crate) limits: Result<Limits, Failure>,
    pub(crate) activity: Option<Result<Activity, Failure>>,
}

impl fmt::Debug for AccountSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountSnapshot")
            .field("kind", &self.kind)
            .field("limits_error", &self.limits.as_ref().err())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Limits {
    /// Codex first, then other IDs in lexical order.
    pub(crate) buckets: Vec<Bucket>,
    pub(crate) ordinary_usage_allowed: Option<bool>,
    pub(crate) available_resets: Option<u64>,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Bucket {
    pub(crate) id: String,
    pub(crate) name: Option<String>,
    /// Shortest first, retaining slot order for equal and unknown durations.
    pub(crate) windows: Vec<Window>,
    pub(crate) credits: Option<Credits>,
    pub(crate) spend: Option<SpendingLimit>,
    pub(crate) spend_control_reached: Option<bool>,
    pub(crate) reached_type: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Slot {
    Primary,
    Secondary,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Window {
    pub(crate) slot: Slot,
    pub(crate) duration_mins: Option<u64>,
    pub(crate) remaining: Option<u8>,
    /// Unix seconds.
    pub(crate) resets_at: Option<i64>,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Credits {
    pub(crate) balance: Option<String>,
    pub(crate) available: Option<bool>,
    pub(crate) unlimited: Option<bool>,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) enum Cap {
    Finite(String),
    Unlimited,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct SpendingLimit {
    pub(crate) used: Option<String>,
    pub(crate) cap: Option<Cap>,
    /// "credit", "usd", or an as-yet unfamiliar provider unit.
    pub(crate) unit: Option<String>,
    pub(crate) remaining: Option<u8>,
    /// Unix seconds.
    pub(crate) resets_at: Option<i64>,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Activity {
    pub(crate) lifetime_tokens: Option<u64>,
    pub(crate) peak_daily_tokens: Option<u64>,
    pub(crate) current_streak_days: Option<u64>,
    pub(crate) longest_streak_days: Option<u64>,
    pub(crate) longest_running_turn_sec: Option<u64>,
    /// Service dates as supplied, with no assumption about the zone or missing days.
    pub(crate) daily: Option<Vec<(String, u64)>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retaining_values_requires_two_known_matching_ids() {
        let owner = Identity {
            user: Some("first".into()),
            workspace: Some("alpha".into()),
        };
        let mut other = owner.clone();

        assert!(owner.same_scope(&other));
        other.workspace = Some("beta".into());
        assert!(!owner.same_scope(&other));
        other.workspace = None;
        assert!(!other.same_scope(&other));
        other.workspace.clone_from(&owner.workspace);
        other.user = Some("second".into());
        assert!(!owner.same_scope(&other));
        other.user = None;
        assert!(!other.same_scope(&other));
    }
}

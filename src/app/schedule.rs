//! Pure account policy. Wall time determines reset instants. Interval limits and
//! server retry floors use the caller's monotonic clock, even after a clock edit.
#![forbid(unsafe_code)]

use std::time::Duration;

use crate::domain::account::{
    AccountKind, AccountRead, AccountSnapshot, Action, Cap, Failure, Limits,
};

const REVEAL_AGE: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(15 * 60);
const DEBOUNCE: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_secs(2);
const MAX_BURST: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Now {
    pub(crate) unix: i64,
    pub(crate) elapsed: Duration,
}

impl Now {
    fn age(self, previous: Self) -> Duration {
        let wall = Duration::from_secs(self.unix.saturating_sub(previous.unix).max(0) as u64);
        wall.max(self.elapsed.saturating_sub(previous.elapsed))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub(crate) generation: u64,
    pub(crate) id: u64,
    pub(crate) action: Action,
}

/// Why automatic reads have stopped. A manual retry cannot override lost consent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Suppression {
    Disconnected,
    HomeChanged,
    Hidden,
    SignInRequired,
    Unsupported,
}

#[derive(Default)]
pub(crate) struct Account {
    generation: u64,
    sequence: u64,
    enabled: bool,
    shown: bool,
    paused: Option<Suppression>,
    active: Option<Request>,
    explicit: bool,
    pending: Option<Action>,
    dirty: bool,

    snapshot: Option<AccountSnapshot>,
    failure: Option<Failure>,
    stale: bool,
    observed: Option<Now>,
    activity_success: Option<i64>,

    retry: Retry,
    manual_after: Duration,
    last_dispatch: Duration,
    burst: Option<Burst>,
    reset: Option<i64>,
    // Keep the dispatch time across owner changes so alternating accounts cannot
    // cause an immediate loop for the same expired reset.
    covered_through: Option<i64>,
}

impl Account {
    /// Called only after the user-approved binding has been durably saved.
    pub(crate) fn connect(&mut self, now: Now) {
        self.disconnect();
        self.enabled = true;
        self.retry.expire_server(now);
    }

    pub(crate) fn disconnect(&mut self) {
        // Retain only the non-identifying server floor across rapid reconnects.
        *self = Self {
            generation: self.generation.saturating_add(1),
            sequence: self.sequence,
            shown: self.shown,
            retry: Retry {
                server: self.retry.server,
                ..Retry::default()
            },
            ..Self::default()
        };
    }

    pub(crate) fn visible(&mut self, shown: bool, now: Now) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;

        if shown {
            self.dirty |= self.observed.is_none_or(|last| now.age(last) >= REVEAL_AGE);
        } else {
            // A running explicit request, especially a browser login, owns its lifetime.
            if self.active.is_some() && !self.explicit {
                self.active = None;
                self.dirty = true;

                // Rapid focus changes cannot launch and cancel a child on every
                // reveal. Count from dispatch so a long hide incurs no extra wait.
                let resume = self.last_dispatch.saturating_add(DEBOUNCE);
                self.retry.local = (resume > now.elapsed).then_some(resume);
            }
            self.discard_pending();
        }
    }

    pub(super) fn discard_pending(&mut self) {
        self.dirty |= self.pending.take() == Some(Action::Refresh);
    }

    pub(crate) fn manual(&mut self, action: Action, now: Now) {
        if !self.enabled || self.paused == Some(Suppression::HomeChanged) {
            return;
        }
        // Never arrange a delayed browser launch or timer-driven read from a hidden tray.
        if (!self.shown || action == Action::SignIn)
            && self.retry.server.is_some_and(|at| at > now.elapsed)
        {
            return;
        }

        match action {
            Action::Refresh => {
                if now.elapsed < self.manual_after {
                    return;
                }
                self.manual_after = now.elapsed.saturating_add(DEBOUNCE);
                if self.active.is_some() {
                    self.explicit = true;
                    return;
                }
                self.pending.get_or_insert(action);
            }
            Action::SignIn if self.paused == Some(Suppression::SignInRequired) => {
                if self.active.is_none() {
                    self.pending = Some(action);
                }
            }
            Action::Activity => {
                let chatgpt = self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.kind == AccountKind::ChatGpt);
                if chatgpt && self.active.is_none_or(|active| active.action != action) {
                    self.pending = Some(action);
                }
            }
            Action::SignIn => {}
        }
    }

    pub(crate) fn local_activity(&mut self, now: Now) {
        if self.suppression().is_some() {
            return;
        }
        let burst = self.burst.get_or_insert(Burst {
            until: now.elapsed.saturating_add(MAX_BURST),
            after: now.elapsed,
        });
        burst.after = now
            .elapsed
            .saturating_add(QUIET)
            .min(burst.until)
            .max(self.last_dispatch.saturating_add(REVEAL_AGE));
    }

    /// Retire the current request ID before signalling cancellation to the worker.
    pub(crate) fn cancel(&mut self) {
        self.active = None;
        self.pending = None;
    }

    /// Relative wait until the worker may accept a request. No timer is needed
    /// while a request is active. Its terminal completion wakes the UI.
    pub(crate) fn next(&self, now: Now) -> Option<Duration> {
        if !self.enabled || self.active.is_some() || self.sequence == u64::MAX {
            return None;
        }

        let delay = if self.pending.is_some() {
            Duration::ZERO
        } else if self.suppression().is_some() {
            return None;
        } else if let Some(at) = self.retry.local {
            at.saturating_sub(now.elapsed)
        } else if self.dirty {
            Duration::ZERO
        } else {
            self.automatic(now)
        };

        let floor = self
            .retry
            .server
            .unwrap_or_default()
            .saturating_sub(now.elapsed);
        Some(delay.max(floor))
    }

    fn automatic(&self, now: Now) -> Duration {
        let Some(last) = self.observed else {
            return Duration::ZERO;
        };

        let mut wait = IDLE.saturating_sub(now.age(last));
        if let Some(reset) = self.reset {
            let seconds = reset.saturating_sub(now.unix).max(0) as u64;
            wait = wait.min(Duration::from_secs(seconds));
        }
        if let Some(burst) = &self.burst {
            wait = wait.min(burst.after.saturating_sub(now.elapsed));
        }
        wait
    }

    /// Peeking does not consume intent. A full command mailbox can retry the same ID.
    pub(crate) fn due(&self, now: Now) -> Option<Request> {
        if !self.next(now)?.is_zero() {
            return None;
        }
        Some(Request {
            generation: self.generation,
            id: self.sequence.checked_add(1)?,
            action: self.pending.unwrap_or(Action::Refresh),
        })
    }

    /// Acknowledge only a command actually accepted by the worker.
    pub(crate) fn started(&mut self, request: Request, now: Now) {
        if self.due(now) != Some(request) {
            return;
        }

        self.sequence = request.id;
        self.active = Some(request);
        self.explicit = self.pending.take().is_some();
        self.dirty = false;
        self.burst = None;
        self.last_dispatch = now.elapsed;
        self.retry.expire_server(now);

        // A single revalidation covers all deadlines already passed at dispatch.
        // A later deadline crossed in flight may still require one catch-up read.
        if self.reset.is_some_and(|reset| reset <= now.unix) {
            self.covered_through = Some(now.unix);
        }
    }

    /// Applies current observations only. An obsolete completion changes no field.
    pub(crate) fn finish(
        &mut self,
        request: Request,
        read: impl Into<AccountRead>,
        now: Now,
    ) -> bool {
        if self.active != Some(request) {
            return false;
        }

        self.active = None;
        self.dirty = false;
        self.paused = None;
        self.failure = None;
        self.stale = false;
        self.retry.expire_server(now);

        let read = read.into();
        self.retry.defer(read.retry_after, now);
        match read.result.and_then(verified) {
            Ok(snapshot) => self.observe(snapshot, now),
            Err(error) => self.failed(request.action, error),
        }
        self.retry
            .record(self.failure, self.paused, request.id, now);
        true
    }

    fn observe(&mut self, mut fresh: AccountSnapshot, now: Now) {
        let old = self.snapshot.take();
        if let Some(previous) = &old
            && (previous.kind != fresh.kind || previous.identity != fresh.identity)
        {
            self.invalidate_owner();
        }

        if fresh.kind != AccountKind::ChatGpt {
            self.paused = Some(if fresh.kind == AccountKind::SignedOut {
                Suppression::SignInRequired
            } else {
                Suppression::Unsupported
            });
            self.observed = Some(now);
            self.activity_success = None;
            self.reset = None;
            self.snapshot = Some(fresh);
            return;
        }

        let same = old.filter(|previous| {
            previous.kind == AccountKind::ChatGpt && previous.identity.same_scope(&fresh.identity)
        });
        if fresh.activity.is_some() || same.is_none() {
            self.update_activity(&fresh, now);
        }
        if let Some(previous) = same {
            if let Err(failure) = fresh.limits
                && transient(failure)
                && previous.limits.is_ok()
            {
                self.failure = Some(failure);
                self.stale = true;
                fresh.limits = previous.limits;
            }
            if fresh.activity.is_none() {
                fresh.activity = previous.activity;
            }
        }

        match &fresh.limits {
            Ok(limits) => {
                if !self.stale {
                    self.observed = Some(now);
                }
                self.reset = next_reset(limits, self.covered_through, now.unix);
            }
            Err(error) => {
                self.observed = None;
                self.reset = None;
                self.failure = Some(*error);
                self.paused = pause(*error);
            }
        }
        self.snapshot = Some(fresh);
    }

    fn update_activity(&mut self, fresh: &AccountSnapshot, now: Now) {
        self.activity_success = matches!(fresh.activity, Some(Ok(_))).then_some(now.unix);
    }

    fn failed(&mut self, action: Action, error: Failure) {
        // With no new account observation, ownership is unconfirmed. Never reuse
        // a quota just because the original user or plan still looks familiar.
        if self.snapshot.is_some()
            || matches!(error, Failure::HomeChanged | Failure::IdentityChanged)
        {
            self.invalidate_owner();
        }
        self.pending = None;
        self.snapshot = None;
        self.failure = Some(error);
        self.observed = None;
        self.activity_success = None;
        self.reset = None;
        self.paused = pause(error);
        if action == Action::SignIn && self.paused.is_none() {
            self.paused = Some(Suppression::SignInRequired);
        }
    }

    fn invalidate_owner(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.pending = None;
        self.burst = None;
    }

    pub(crate) fn snapshot(&self) -> Option<&AccountSnapshot> {
        self.snapshot.as_ref()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn stale(&self) -> bool {
        self.stale
    }

    /// Unix seconds of the retained successful observation, never of a failed attempt.
    pub(crate) fn last_success(&self) -> Option<i64> {
        self.observed.map(|last| last.unix)
    }

    pub(crate) fn activity_success(&self) -> Option<i64> {
        self.activity_success
    }

    pub(crate) fn failure(&self) -> Option<Failure> {
        self.failure
    }

    pub(crate) fn active(&self) -> Option<Request> {
        self.active
    }

    pub(super) fn sign_in_queued(&self) -> bool {
        self.pending == Some(Action::SignIn)
    }

    /// Absolute monotonic retry deadline, including any server delay. Only
    /// `next` determines whether to arm an actual timer.
    pub(crate) fn retry_deadline(&self) -> Option<Duration> {
        self.retry.local.max(self.retry.server)
    }

    pub(crate) fn suppression(&self) -> Option<Suppression> {
        if !self.enabled {
            Some(Suppression::Disconnected)
        } else {
            self.paused.or((!self.shown).then_some(Suppression::Hidden))
        }
    }
}

/// A field that reports a change of ownership invalidates the entire observation.
fn verified(snapshot: AccountSnapshot) -> Result<AccountSnapshot, Failure> {
    let limits = snapshot.limits.as_ref().err();
    let activity = snapshot.activity.as_ref().and_then(|a| a.as_ref().err());
    for error in [Failure::HomeChanged, Failure::IdentityChanged] {
        if limits == Some(&error) || activity == Some(&error) {
            return Err(error);
        }
    }

    Ok(snapshot)
}

fn next_reset(limits: &Limits, covered: Option<i64>, unix: i64) -> Option<i64> {
    limits
        .buckets
        .iter()
        .flat_map(|bucket| {
            let timed = bucket.windows.iter().filter_map(|window| window.resets_at);
            let spend = bucket
                .spend
                .as_ref()
                .filter(|spend| matches!(spend.cap, Some(Cap::Finite(_))))
                .and_then(|spend| spend.resets_at);
            timed.chain(spend)
        })
        // A clock correction can put a new future reset before the last dispatch.
        .filter(|reset| *reset > unix || covered.is_none_or(|at| *reset > at))
        .min()
}

fn transient(error: Failure) -> bool {
    matches!(
        error,
        Failure::Service | Failure::Transport | Failure::TimedOut
    )
}

fn pause(error: Failure) -> Option<Suppression> {
    match error {
        Failure::MissingCli
        | Failure::UnsupportedVersion
        | Failure::UnsupportedProvider
        | Failure::Protocol => Some(Suppression::Unsupported),
        Failure::SignInFailed => Some(Suppression::SignInRequired),
        Failure::HomeChanged => Some(Suppression::HomeChanged),
        _ => None,
    }
}

struct Burst {
    until: Duration,
    after: Duration,
}

#[derive(Default)]
struct Retry {
    local: Option<Duration>,
    server: Option<Duration>,
    failures: usize,
}

impl Retry {
    fn expire_server(&mut self, now: Now) {
        self.server = self.server.filter(|deadline| *deadline > now.elapsed);
    }

    fn defer(&mut self, delay: Option<Duration>, now: Now) {
        if let Some(delay) = delay {
            self.server = self.server.max(Some(now.elapsed.saturating_add(delay)));
        }
    }

    fn record(&mut self, failure: Option<Failure>, paused: Option<Suppression>, id: u64, now: Now) {
        self.local = None;
        if failure.is_none() || paused.is_some() {
            self.failures = 0;
            return;
        }

        const DELAYS: [u64; 4] = [60, 120, 300, 900];
        let seconds = DELAYS[self.failures];
        self.failures = (self.failures + 1).min(DELAYS.len() - 1);
        let seed = u64::from(now.elapsed.subsec_nanos()) ^ id;
        let jitter = Duration::from_millis(seed % (seconds * 100).min(10_000));
        self.local = Some(
            now.elapsed
                .saturating_add(Duration::from_secs(seconds))
                .saturating_add(jitter),
        );
    }
}

#[cfg(test)]
mod tests;

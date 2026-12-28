//! One local source, independent of the connected account. Only acknowledged
//! settings can authorize a scan. Revocation is effective before the write.

use std::time::Duration;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use super::preferences::Problem;
use super::{AppState, Command, Page};
use crate::domain::usage::{Digest, HistoryError, UsageSnapshot};

pub(crate) struct Folder {
    pub(crate) path: String,
    pub(crate) scope: Digest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ticket {
    pub(crate) generation: u64,
    pub(crate) calendar: u64,
}

#[derive(Clone)]
pub(crate) struct Plan {
    pub(crate) scope: Digest,
    pub(crate) ticket: Ticket,
    pub(crate) refresh: u64,
    pub(crate) zone: TimeZone,
}

pub(crate) struct Observation {
    pub(crate) ticket: Ticket,
    pub(crate) sequence: u64,
    pub(crate) watching: bool,
    pub(crate) summaries: Box<[UsageSnapshot; 3]>,
}

#[derive(Default)]
pub(crate) struct History {
    pub(crate) preview: Option<Result<Folder, HistoryError>>,
    pub(super) inspect_id: Option<u64>,
    pub(super) rebuild: Option<Digest>,
    pub(super) from_details: bool,
    pub(crate) cleanup_failed: bool,
    pub(crate) residual: Option<Result<(), HistoryError>>,
    pub(crate) problem: Option<HistoryError>,
    pub(crate) latest: Option<Observation>,
    scope: Option<Digest>,
    ticket: Ticket,
    day: Option<Date>,
    observed_tokens: Option<u64>,
    boundary: Option<i64>,
    zone: Option<TimeZone>,
    paused: bool,
    shown: bool,
    sequence: u64,
    refresh: u64,
}

impl History {
    pub(crate) fn inspection(&self) -> (u64, u64) {
        (self.sequence, self.ticket.generation)
    }

    pub(super) fn dismiss(&mut self) {
        self.preview = None;
        self.inspect_id = None;
        self.from_details = false;
    }

    pub(super) fn inspect(&mut self, from: Page) {
        self.from_details =
            from == Page::Usage || (from == Page::HistoryConsent && self.from_details);
        self.sequence = self.sequence.saturating_add(1);
        self.inspect_id = Some(self.sequence);
        self.preview = None;
    }

    pub(super) fn folder(&mut self, id: u64, result: Result<Folder, HistoryError>) {
        if self.inspect_id == Some(id) {
            self.inspect_id = None;
            self.preview = Some(result);
        }
    }

    pub(crate) fn plan(&self) -> Option<Plan> {
        if self.paused || self.problem.is_some() {
            return None;
        }
        Some(Plan {
            scope: self.scope?,
            ticket: self.ticket,
            refresh: self.refresh,
            zone: self.zone.clone()?,
        })
    }

    fn invalidate(&mut self) {
        self.observed_tokens = None;
        self.ticket.generation = self.ticket.generation.saturating_add(1);
        self.latest = None;
        self.problem = None;
    }

    fn revise(&mut self) {
        self.observed_tokens = None;
        self.ticket.calendar = self.ticket.calendar.saturating_add(1);
        self.latest = None;
    }

    pub(super) fn clock_changed(&mut self) {
        self.day = None;
        self.boundary = None;
    }

    fn calendar(&mut self, now: Timestamp, zone: &TimeZone) {
        let day = zone.to_datetime(now).date();
        if self.day == Some(day) && self.zone.as_ref() == Some(zone) {
            return;
        }

        self.revise();
        self.day = Some(day);
        self.zone = Some(zone.clone());
        self.boundary = day
            .tomorrow()
            .ok()
            .and_then(|date| zone.to_timestamp(date.at(0, 0, 0, 0)).ok())
            .map(|midnight| midnight.as_second())
            .filter(|&second| second > now.as_second());
    }

    pub(super) fn refresh(&mut self) {
        if matches!(
            self.problem,
            Some(HistoryError::DiskFull | HistoryError::Unavailable)
        ) {
            self.invalidate();
        }
        self.refresh = self.refresh.saturating_add(1);
    }
}

impl AppState {
    pub(crate) fn history_deadline(&self) -> Option<Duration> {
        let source = &self.history;
        if source.scope.is_none() || source.paused || source.problem.is_some() {
            return None;
        }
        let wait = source.boundary?.saturating_sub(self.clock.now.unix).max(0);
        Some(Duration::from_secs(wait as u64))
    }

    pub(super) fn index_status(&mut self, status: Result<bool, HistoryError>) {
        // The worker never authorizes access. Its probe can finish after the
        // user chooses a folder or requests removal.
        if self.prefs.history.is_some()
            || self.prefs.pending_cleanup
            || !self.persistence.writable()
        {
            return;
        }

        self.history.residual = match status {
            Ok(false) => None,
            Ok(true) => Some(Ok(())),
            Err(error) => Some(Err(error)),
        };
        if self.page == Page::HistoryRemoval && !self.may_clear_history() {
            self.finish_history_consent();
        }
    }

    pub(crate) fn may_clear_history(&self) -> bool {
        // A rebuild can replace the index under an open removal prompt.
        // Require a new decision once the destination has settled.
        !self.prefs.pending_cleanup
            && self.history.rebuild.is_none()
            && !self.desktop.suppressed()
            && self.persistence.writable()
            && self.sample.is_none()
            && (self.prefs.history.is_some() || self.history.residual == Some(Ok(())))
    }

    pub(crate) fn may_enable_history(&self) -> bool {
        !self.prefs.pending_cleanup
            && !matches!(self.history.residual, Some(Err(_)))
            && self.history.rebuild.is_none()
            && (self.prefs.history.is_none()
                || self.prefs.history_paused
                || self.history.problem == Some(HistoryError::RebuildRequired))
            && self.persistence.writable()
            && self.persistence.problem != Some(Problem::Write)
            && !self.desktop.suppressed()
            && self.sample.is_none()
    }

    pub(crate) fn replacing_history(&self, scope: Digest) -> bool {
        self.prefs.history.is_some_and(|id| id != scope)
            || self.history.problem == Some(HistoryError::RebuildRequired)
    }

    pub(super) fn grant_history(&mut self) {
        let Some(Ok(folder)) = self.history.preview.take() else {
            return;
        };
        if self.replacing_history(folder.scope) {
            // Persist a pause on the old scope. Only an explicit removal may
            // leave an unconditional cleanup instruction across restarts.
            self.prefs.history_paused = true;
            self.history.rebuild = Some(folder.scope);
        } else {
            self.prefs.history = Some(folder.scope);
            self.prefs.history_paused = false;
        }
        self.finish_history_consent();
    }

    pub(super) fn clear_history(&mut self) {
        self.prefs.history = None;
        self.prefs.history_paused = false;
        self.prefs.pending_cleanup = true;
        self.history.rebuild = None;
        self.history.cleanup_failed = false;
        self.finish_history_consent();
    }

    fn finish_history_consent(&mut self) {
        self.history.invalidate();
        self.page = Page::Usage;
        if !self.history.from_details {
            self.opener = Some(Command::Tokens);
        }
        self.focus = Some(Command::Back);
    }

    pub(super) fn history_problem(&mut self, ticket: Ticket, error: HistoryError) {
        if self.history.ticket != ticket || self.history.scope.is_none() {
            return;
        }
        if error == HistoryError::ScopeChanged {
            self.prefs.history_paused = true;
        }
        self.history.invalidate();
        self.history.problem = Some(error);
    }

    pub(super) fn usage_observed(&mut self, observed: Observation) {
        let source = &mut self.history;
        if observed.ticket != source.ticket
            || source.scope.is_none()
            || source.paused
            || source.problem.is_some()
            || observed.summaries.iter().any(|s| Some(s.end) != source.day)
        {
            return;
        }

        if source
            .latest
            .as_ref()
            .is_some_and(|last| observed.sequence <= last.sequence)
        {
            return;
        }

        let today = &observed.summaries[0];
        if !today.indexing
            && let Some(totals) = today.totals
        {
            if source
                .observed_tokens
                .is_some_and(|previous| totals.tokens > previous)
            {
                self.connection.account.local_activity(self.clock.now);
            }
            source.observed_tokens = Some(totals.tokens);
        }
        source.latest = Some(observed);
    }

    pub(super) fn synchronize_history(&mut self) {
        if !matches!(self.page, Page::HistoryConsent | Page::HistoryRemoval) {
            self.history.dismiss();
        }

        let scope = self
            .persistence
            .persisted()
            .filter(|p| {
                !p.history_paused && !self.prefs.history_paused && self.persistence.writable()
            })
            .and_then(|p| p.history)
            .filter(|&id| !self.exiting && Some(id) == self.prefs.history);
        let shown = self.widget_visible();
        let paused = self.desktop.locked || self.desktop.suspended;
        let source = &mut self.history;
        if self.prefs.history.is_some()
            || self.prefs.pending_cleanup
            || !self.persistence.writable()
        {
            source.residual = None;
        }
        if scope != source.scope {
            source.invalidate();
            source.scope = scope;
            source.clock_changed();
        }
        if source.paused != paused {
            source.paused = paused;
            source.revise();
            source.clock_changed();
        }
        if scope.is_some() && !paused {
            if shown && !source.shown && source.latest.as_ref().is_some_and(|last| !last.watching) {
                source.refresh();
            }
            if let Ok(now) = Timestamp::from_second(self.clock.now.unix) {
                source.calendar(now, &self.clock.zone);
            }
        }
        source.shown = shown;
    }
}

#[cfg(test)]
mod tests;

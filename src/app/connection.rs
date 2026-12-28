//! Permission is durable. The displayed folder, account and service data never are.

use std::time::Duration;

use jiff::tz::TimeZone;

use super::preferences::Problem;
use super::schedule::{Account, Now, Request, Suppression};
use super::{AppState, Binding, Command, Page};
use crate::domain::account::{AccountKind, AccountRead, Action, Bucket, Failure, Limits};

#[derive(Clone)]
pub(crate) struct Clock {
    pub(crate) now: Now,
    pub(crate) zone: TimeZone,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            now: Now {
                unix: 0,
                elapsed: Duration::ZERO,
            },
            zone: TimeZone::UTC,
        }
    }
}

pub(crate) struct Location {
    pub(crate) path: String,
    pub(crate) binding: Binding,
}

pub(super) const BUCKETS_PER_PAGE: usize = 8;
pub(super) const DAYS_PER_PAGE: usize = 14;

#[derive(Default)]
pub(crate) struct Connection {
    pub(crate) account: Account,
    pub(crate) bound: Option<Binding>,
    pub(crate) preview: Option<Result<Location, Failure>>,
    pub(crate) home_changed: bool,
    pub(super) from_account: bool,
    pub(super) inspect_id: Option<u64>,
    sequence: u64,
    tray_refresh: bool,
    selected: Option<String>,
    pub(super) bucket_page: usize,
    pub(super) activity_page: usize,
}

impl Connection {
    pub(crate) fn inspection(&self) -> u64 {
        self.sequence
    }

    pub(super) fn dismiss(&mut self) {
        self.preview = None;
        self.inspect_id = None;
        self.from_account = false;
    }

    pub(super) fn inspect(&mut self, from: Page) {
        self.from_account = from == Page::Account || (from == Page::Consent && self.from_account);
        self.sequence = self.sequence.saturating_add(1);
        self.inspect_id = Some(self.sequence);
        self.preview = None;
    }

    pub(crate) fn chatgpt(&self) -> bool {
        self.account
            .snapshot()
            .is_some_and(|s| s.kind == AccountKind::ChatGpt)
    }

    pub(crate) fn signing_in(&self) -> bool {
        self.account.sign_in_queued()
            || self
                .account
                .active()
                .is_some_and(|request| request.action == Action::SignIn)
    }

    pub(crate) fn signed_out(&self) -> bool {
        self.account.suppression() == Some(Suppression::SignInRequired)
    }

    pub(crate) fn limits(&self) -> Option<&Limits> {
        self.account
            .snapshot()
            .filter(|s| s.kind == AccountKind::ChatGpt)?
            .limits
            .as_ref()
            .ok()
    }

    pub(crate) fn selected(&self) -> Option<&Bucket> {
        let limits = self.limits()?;
        self.selected
            .as_ref()
            .and_then(|id| limits.buckets.iter().find(|b| b.id == *id))
            .or_else(|| limits.buckets.first())
    }

    pub(super) fn select(&mut self, index: usize) {
        if let Some(bucket) = self.limits().and_then(|limits| limits.buckets.get(index)) {
            self.selected = Some(bucket.id.clone());
            self.bucket_page = index / BUCKETS_PER_PAGE;
        }
    }
}

impl AppState {
    pub(super) fn browse_limits(&mut self, page: usize) {
        let start = page.saturating_mul(BUCKETS_PER_PAGE);
        if self.page == Page::Account
            && self
                .connection
                .limits()
                .is_some_and(|s| start < s.buckets.len())
        {
            self.connection.bucket_page = page;
            self.focus = Some(Command::Bucket(start));
        }
    }

    pub(super) fn browse_activity(&mut self, page: usize) {
        if self.page != Page::Activity {
            return;
        }
        let days = self
            .connection
            .account
            .snapshot()
            .and_then(|s| s.activity.as_ref()?.as_ref().ok())
            .and_then(|a| a.daily.as_ref());
        if days.is_some_and(|d| page.saturating_mul(DAYS_PER_PAGE) < d.len()) {
            self.connection.activity_page = page;
            self.focus = Some(Command::Back);
        }
    }

    pub(crate) fn may_connect(&self) -> bool {
        self.prefs.account.is_none()
            && self.sample.is_none()
            && self.persistence.writable()
            && self.persistence.problem != Some(Problem::Write)
            && !self.desktop.suppressed()
    }

    pub(super) fn grant(&mut self) {
        if let Some(Ok(location)) = self.connection.preview.take() {
            self.prefs.account = Some(location.binding);
            self.connection.tray_refresh = self.drawing_failed;
            self.connection.home_changed = false;
            self.connection.dismiss();
            self.page = Page::Account;
            self.opener = Some(Command::Account);
            self.focus = Some(Command::Back);
        }
    }

    pub(super) fn disconnect(&mut self) {
        self.prefs.account = None;
        self.connection.tray_refresh = false;
        self.connection.dismiss();
        if self.page != Page::Summary {
            self.page = Page::Account;
            self.opener = Some(Command::Account);
            self.focus = Some(Command::Back);
        }
    }

    pub(super) fn synchronize_account(&mut self) {
        let authorized = self
            .persistence
            .persisted()
            .and_then(|p| p.account)
            .filter(|binding| !self.exiting && Some(*binding) == self.prefs.account);
        let source = &mut self.connection;
        if source.bound != authorized {
            source.bound = authorized;
            source.selected = None;
            source.bucket_page = 0;
            source.activity_page = 0;
            if authorized.is_some() {
                source.account.connect(self.clock.now);
            } else {
                source.account.disconnect();
            }
        }

        if self.page != Page::Consent {
            self.connection.dismiss();
        }

        // A tray action may be waiting for a cancelled child while the widget
        // is already hidden. Retire queued work without cancelling an active login.
        if self.desktop.suppressed() {
            self.connection.account.discard_pending();
        }

        let visible = self.widget_visible();
        self.connection.account.visible(visible, self.clock.now);

        // An explicit tray connection requests one initial check after saving.
        // A hidden or failed widget still has no automatic quota schedule.
        if authorized.is_some()
            && std::mem::take(&mut self.connection.tray_refresh)
            && !self.desktop.suppressed()
        {
            self.connection
                .account
                .manual(Action::Refresh, self.clock.now);
        }
    }

    pub(super) fn observed(&mut self, request: Request, read: AccountRead) {
        let connection = &mut self.connection;
        let same = connection
            .account
            .snapshot()
            .zip(read.result.as_ref().ok())
            .is_some_and(|(previous, next)| previous.identity.same_scope(&next.identity));
        if !connection.account.finish(request, read, self.clock.now) {
            return;
        }

        if !same
            || connection
                .selected
                .as_ref()
                .is_some_and(|id| connection.selected().is_none_or(|b| b.id != *id))
        {
            connection.selected = None;
            connection.bucket_page = 0;
        }
        if !same || request.action == Action::Activity {
            connection.activity_page = 0;
        }
        if connection.limits().is_none_or(|l| {
            connection.bucket_page.saturating_mul(BUCKETS_PER_PAGE) >= l.buckets.len()
        }) {
            connection.bucket_page = 0;
        }
        if connection.account.suppression() == Some(Suppression::HomeChanged) {
            if self
                .prefs
                .account
                .is_some_and(|a| Some(a.home) == self.prefs.history)
            {
                self.prefs.history_paused = true;
            }
            connection.home_changed = true;
            self.prefs.account = None;
        }
        if self.page == Page::Activity && !connection.chatgpt() {
            self.page = Page::Account;
            self.focus = Some(Command::Back);
        }
    }
}

#[cfg(test)]
mod tests;

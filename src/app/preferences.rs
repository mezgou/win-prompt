//! Track the last acknowledged settings separately from tentative UI choices.
//! Every accepted write is immutable until its matching result arrives.

use super::connection::{Connection, Location};
use super::history::{Folder, History};
use super::{AppState, Command, Page, Preferences};
use crate::domain::account::Failure;
use crate::domain::usage::{Digest, HistoryError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadError {
    Newer,
    Invalid,
    Unreadable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Problem {
    Read(ReadError),
    Changed,
    Write,
    Startup,
    Worker,
}

impl Problem {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Read(ReadError::Newer) => "Settings require a newer version of WinPrompt.",
            Self::Read(ReadError::Invalid) => "Settings are damaged. Data sources are off.",
            Self::Read(ReadError::Unreadable) => "Couldn’t load settings. Data sources are off.",
            Self::Changed => "Saved settings changed or became unavailable. Data sources are off.",
            Self::Write => "Couldn’t save preferences. Changes may be lost on exit.",
            Self::Startup => "Couldn’t change startup. Check Windows Startup Apps.",
            Self::Worker => "The local worker stopped. Restart WinPrompt to retry.",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SavedHistory {
    Off,
    Paused,
    Enabled,
    Cleanup,
}

/// Disclose the effects of reloading without adopting the candidate's grants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SavedAccess {
    Missing,
    Saved {
        account: bool,
        history: SavedHistory,
    },
}

impl From<&Preferences> for SavedAccess {
    fn from(prefs: &Preferences) -> Self {
        let history = if prefs.pending_cleanup {
            SavedHistory::Cleanup
        } else if prefs.history_paused {
            SavedHistory::Paused
        } else if prefs.history.is_some() {
            SavedHistory::Enabled
        } else {
            SavedHistory::Off
        };
        Self::Saved {
            account: prefs.account.is_some(),
            history,
        }
    }
}

#[derive(Default)]
enum Reload {
    #[default]
    Idle,
    Requested,
    Ready(SavedAccess),
    Confirmed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    Read,
    Review,
    Apply,
    Save(Box<Preferences>),
    Startup(bool),
    Inspect(u64),
    Folder(u64),
    ClearIndex,
    Rebuild { previous: Digest, next: Digest },
}

pub(crate) enum Outcome {
    Read(Result<Preferences, ReadError>, Option<bool>),
    Reviewed(Result<SavedAccess, ReadError>),
    Changed,
    Saved(bool),
    Startup(Option<bool>),
    Location(Result<Location, Failure>),
    Folder(Result<Folder, HistoryError>),
    Cleared(bool),
    Rebuilt(Result<(), HistoryError>),
    Failed,
}

#[derive(Default)]
pub(crate) struct Persistence {
    acknowledged: Option<Preferences>,
    sending: Option<Operation>,
    pub(crate) problem: Option<Problem>,
    pub(crate) registered: Option<bool>,
    want_startup: Option<bool>,
    restoring: bool,
    reload: Reload,
}

impl Persistence {
    pub(super) fn persisted(&self) -> Option<&Preferences> {
        self.acknowledged.as_ref()
    }

    pub(crate) fn loading(&self) -> bool {
        self.acknowledged.is_none() && self.problem.is_none() && !self.restoring
    }

    pub(crate) fn writable(&self) -> bool {
        self.acknowledged.is_some() && self.problem != Some(Problem::Worker)
    }

    pub(super) fn toggle_startup(&mut self) {
        if self.writable()
            && !matches!(self.sending, Some(Operation::Startup(_)))
            && let Some(enabled) = self.registered
        {
            self.want_startup = Some(!enabled);
        }
    }

    pub(super) fn retry(&mut self) {
        if matches!(self.problem, Some(Problem::Write | Problem::Startup)) {
            self.problem = None;
        }
    }

    pub(crate) fn can_reload(&self) -> bool {
        matches!(
            self.problem,
            Some(Problem::Changed | Problem::Read(ReadError::Unreadable))
        )
    }

    pub(crate) fn reviewed(&self) -> Option<SavedAccess> {
        match self.reload {
            Reload::Ready(access) => Some(access),
            _ => None,
        }
    }

    pub(super) fn review(&mut self) {
        if self.can_reload() && self.sending.is_none() && matches!(self.reload, Reload::Idle) {
            self.reload = Reload::Requested;
        }
    }

    pub(crate) fn reviewing(&self) -> bool {
        matches!(self.reload, Reload::Requested | Reload::Ready(_))
    }

    pub(super) fn dismiss_review(&mut self) {
        if self.reviewing() {
            self.reload = Reload::Idle;
        }
    }

    pub(super) fn confirm_reload(&mut self) {
        if self.reviewed().is_some() {
            self.reload = Reload::Confirmed;
            self.problem = None;
        }
    }

    pub(super) fn recover(&mut self, prefs: &mut Preferences) {
        if !matches!(
            self.problem,
            Some(Problem::Read(ReadError::Invalid | ReadError::Newer))
        ) {
            return;
        }

        *prefs = Preferences::default();
        self.acknowledged = None;
        self.restoring = true;
        self.problem = None;
    }

    pub(super) fn result(
        &mut self,
        outcome: Outcome,
        prefs: &mut Preferences,
        source: &mut Connection,
        history: &mut History,
    ) -> Result<(), Problem> {
        let operation = self.sending.take();
        match (operation, outcome) {
            (Some(Operation::Folder(id)), Outcome::Folder(result)) => history.folder(id, result),
            (Some(Operation::ClearIndex), Outcome::Cleared(ok)) => {
                history.cleanup_failed = !ok;
                if ok {
                    prefs.pending_cleanup = false;
                }
            }
            (Some(Operation::Rebuild { previous, next }), Outcome::Rebuilt(result)) => {
                if history.rebuild.take() == Some(next) && prefs.history == Some(previous) {
                    match result {
                        Ok(()) => {
                            prefs.history = Some(next);
                            prefs.history_paused = false;
                        }
                        Err(error) => history.problem = Some(error),
                    }
                }
            }
            (Some(Operation::Inspect(id)), Outcome::Location(result)) => {
                if source.inspect_id == Some(id) {
                    source.inspect_id = None;
                    source.preview = Some(result);
                }
            }
            (Some(Operation::Review), Outcome::Reviewed(result)) => {
                if matches!(self.reload, Reload::Requested) {
                    match result {
                        Ok(access) => self.reload = Reload::Ready(access),
                        Err(error) => {
                            self.reload = Reload::Idle;
                            self.problem = Some(Problem::Read(error));
                        }
                    }
                }
            }
            (Some(Operation::Read | Operation::Apply), Outcome::Read(result, registered)) => {
                self.reload = Reload::Idle;
                self.registered = registered;
                match result {
                    Ok(loaded) => {
                        prefs.clone_from(&loaded);
                        self.acknowledged = Some(loaded);
                        self.problem = None;
                    }
                    Err(error) => {
                        *prefs = Preferences::default();
                        self.acknowledged = None;
                        self.problem = Some(Problem::Read(error));
                    }
                }
            }
            (Some(Operation::Save(saved)), Outcome::Saved(true)) => {
                self.acknowledged = Some(*saved);
                self.restoring = false;
                if self.problem == Some(Problem::Write) {
                    self.problem = None;
                }
            }
            (Some(Operation::Save(_)), Outcome::Saved(false)) => {
                self.problem = Some(Problem::Write)
            }
            (Some(Operation::Startup(requested)), Outcome::Startup(actual)) => {
                self.registered = actual.or(self.registered);
                if actual == Some(requested) {
                    prefs.startup = requested;
                    if self.problem == Some(Problem::Startup) {
                        self.problem = None;
                    }
                } else {
                    self.problem = Some(Problem::Startup);
                }
            }
            (_, Outcome::Changed) => return Err(Problem::Changed),
            _ => return Err(Problem::Worker),
        }
        Ok(())
    }

    pub(super) fn accepted(&mut self, operation: Operation) {
        if matches!(operation, Operation::Startup(_)) {
            self.want_startup = None;
        }
        self.sending = Some(operation);
    }
}

impl AppState {
    /// Retire the entire old decision, including an accepted but unacknowledged
    /// edit. Keep placement and visibility until a reviewed file takes over.
    pub(super) fn stop_sources(&mut self, problem: Problem) {
        self.persistence = Persistence {
            // Windows owns the startup entry. Preserve its last observation
            // for a reset. A successful reload samples it again.
            registered: self.persistence.registered,
            problem: Some(problem),
            ..Default::default()
        };
        self.disconnect();
        self.connection.home_changed = false;
        self.prefs.history = None;
        self.prefs.history_paused = false;
        self.prefs.pending_cleanup = false;
        self.history.cleanup_failed = false;
        self.history.rebuild = None;
        self.history.problem = None;

        self.held = None;
        self.page = Page::Summary;
        self.opener = None;
        self.focus = self.visit.then_some(Command::Account);
    }

    pub(crate) fn settled(&self) -> bool {
        self.persistence.sending.is_none() && self.pending().is_none()
    }

    pub(crate) fn pending(&self) -> Option<Operation> {
        let writes = &self.persistence;
        if self.sample.is_some() || writes.sending.is_some() {
            return None;
        }
        if matches!(writes.reload, Reload::Requested) {
            return Some(Operation::Review);
        }
        if matches!(writes.reload, Reload::Confirmed) {
            return Some(Operation::Apply);
        }
        // A reset authorizes defaults only. Edits made while the replacement
        // is pending can be saved after that exact write succeeds.
        if writes.restoring && writes.problem.is_none() {
            return Some(Operation::Save(Box::default()));
        }
        if writes.loading() {
            return Some(Operation::Read);
        }
        if !writes.writable() || writes.problem == Some(Problem::Write) {
            return None;
        }

        if let Some(enabled) = writes.want_startup {
            return Some(Operation::Startup(enabled));
        }
        if writes.acknowledged.as_ref() != Some(&self.prefs) {
            return Some(Operation::Save(Box::new(self.prefs.clone())));
        }
        if self.prefs.pending_cleanup && !self.history.cleanup_failed {
            return Some(Operation::ClearIndex);
        }
        if let Some(next) = self.history.rebuild
            && let Some(previous) = self.prefs.history
            && self.prefs.history_paused
        {
            return Some(Operation::Rebuild { previous, next });
        }
        if let Some(id) = self.history.inspect_id {
            return Some(Operation::Folder(id));
        }
        if let Some(id) = self.connection.inspect_id {
            return Some(Operation::Inspect(id));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::view::Sample;
    use crate::app::{Command, Event};
    use crate::domain::period::Period;

    fn submit(state: &mut AppState, operation: Operation) {
        assert_eq!(state.pending(), Some(operation.clone()));
        state.update(Event::Accepted(operation), &[]);
        assert_eq!(state.pending(), None);
        assert!(!state.settled());
    }

    fn loaded(prefs: Preferences, actual: bool) -> AppState {
        let mut state = AppState::default();
        submit(&mut state, Operation::Read);
        state.update(
            Event::Completed(Outcome::Read(Ok(prefs), Some(actual))),
            &[],
        );
        state
    }

    #[test]
    fn acknowledged_edits_cannot_overwrite_newer_choices() {
        let mut state = loaded(Preferences::default(), false);
        state.update(Event::Command(Command::Quiet), &[]);
        let first = state.prefs.clone();
        submit(&mut state, Operation::Save(Box::new(first.clone())));

        state.update(Event::Command(Command::Select(Period::SevenDays)), &[]);
        state.update(Event::Command(Command::Select(Period::ThisMonth)), &[]);
        state.update(Event::Completed(Outcome::Saved(true)), &[]);

        assert_eq!(state.persistence.acknowledged, Some(first));
        assert_eq!(state.prefs.period, Period::ThisMonth);
        let latest = state.prefs.clone();
        submit(&mut state, Operation::Save(Box::new(latest)));
        state.update(Event::Completed(Outcome::Saved(true)), &[]);
        assert!(state.settled());
    }

    #[test]
    fn exit_finishes_accepted_preferences_without_reactivating_sources() {
        let mut state = loaded(Preferences::default(), false);
        state.prefs.history = Some([7; 32]);
        let first = state.pending().unwrap();
        submit(&mut state, first);
        state.update(Event::Command(Command::Quiet), &[]);
        state.update(Event::Command(Command::Startup), &[]);

        state.update(Event::Command(Command::Exit), &[]);
        state.update(Event::Command(Command::Quiet), &[]);
        state.update(Event::Completed(Outcome::Saved(true)), &[]);
        assert!(state.history.plan().is_none());
        assert!(state.prefs.quiet);
        submit(&mut state, Operation::Startup(true));
        state.update(Event::Completed(Outcome::Startup(Some(true))), &[]);

        let final_save = Preferences {
            quiet: true,
            startup: true,
            history: Some([7; 32]),
            ..Default::default()
        };
        submit(&mut state, Operation::Save(Box::new(final_save.clone())));
        state.update(Event::Completed(Outcome::Saved(true)), &[]);

        assert_eq!(state.persistence.persisted(), Some(&final_save));
        assert!(state.history.plan().is_none());
        assert!(state.settled());
    }

    #[test]
    fn failed_writes_require_explicit_retry_and_never_advance_the_snapshot() {
        let mut state = loaded(Preferences::default(), false);
        state.update(Event::Command(Command::Quiet), &[]);
        let requested = state.pending().unwrap();
        submit(&mut state, requested.clone());
        state.update(Event::Completed(Outcome::Saved(false)), &[]);

        assert_eq!(state.persistence.problem, Some(Problem::Write));
        assert_eq!(state.persistence.acknowledged, Some(Preferences::default()));
        assert_eq!(state.pending(), None);
        state.update(Event::Command(Command::RetryPreferences), &[]);
        submit(&mut state, requested);
    }

    #[test]
    fn an_unmatched_completion_retires_both_sources() {
        let mut state = loaded(
            Preferences {
                account: Some(crate::app::Binding {
                    home: [1; 32],
                    cli: [2; 32],
                }),
                history: Some([3; 32]),
                ..Default::default()
            },
            false,
        );
        assert!(state.connection.bound.is_some() && state.history.plan().is_some());

        state.update(Event::Completed(Outcome::Saved(true)), &[]);
        assert_eq!(state.persistence.problem, Some(Problem::Worker));
        assert!(state.connection.bound.is_none() && state.history.plan().is_none());
        assert!(state.persistence.persisted().is_none());
        assert!(state.settled());
    }

    #[test]
    fn recovery_is_the_only_way_to_replace_a_newer_or_invalid_file() {
        for error in [ReadError::Invalid, ReadError::Newer] {
            let mut state = AppState::default();
            submit(&mut state, Operation::Read);
            state.update(
                Event::Completed(Outcome::Read(Err(error), Some(false))),
                &[],
            );

            state.update(Event::Command(Command::Quiet), &[]);
            state.update(Event::Command(Command::Startup), &[]);
            assert_eq!(state.pending(), None);
            assert!(state.prefs.history.is_none() && state.prefs.account.is_none());

            state.update(Event::Command(Command::RecoverPreferences), &[]);
            submit(&mut state, Operation::Save(Box::default()));
        }
    }

    #[test]
    fn recovery_persists_only_reviewed_defaults_before_later_edits() {
        let mut state = AppState::default();
        submit(&mut state, Operation::Read);
        state.update(
            Event::Completed(Outcome::Read(Err(ReadError::Invalid), Some(false))),
            &[],
        );
        state.update(Event::Command(Command::RecoverPreferences), &[]);
        submit(&mut state, Operation::Save(Box::default()));
        state.update(Event::Completed(Outcome::Saved(false)), &[]);

        state.update(Event::Command(Command::Quiet), &[]);
        state.update(Event::Command(Command::Startup), &[]);
        assert!(!state.persistence.writable());
        assert!(state.persistence.persisted().is_none());
        assert!(state.settled());
        state.update(Event::Command(Command::RetryPreferences), &[]);
        submit(&mut state, Operation::Save(Box::default()));
        state.update(Event::Completed(Outcome::Saved(true)), &[]);

        assert!(state.persistence.writable());
        assert!(state.prefs.quiet);
        assert_eq!(
            state.pending(),
            Some(Operation::Save(Box::new(state.prefs.clone())))
        );
    }

    #[test]
    fn startup_never_restores_a_setting_changed_by_windows() {
        let settings = Preferences {
            startup: true,
            ..Default::default()
        };
        let mut state = loaded(settings, false);
        assert_eq!(state.persistence.registered, Some(false));
        assert_eq!(state.pending(), None);

        state.update(Event::Command(Command::Startup), &[]);
        submit(&mut state, Operation::Startup(true));
        state.update(Event::Completed(Outcome::Startup(None)), &[]);
        assert_eq!(state.persistence.problem, Some(Problem::Startup));
        assert_eq!(state.persistence.registered, Some(false));
        assert!(state.settled());
    }

    #[test]
    fn sample_mode_never_queues_reads_or_writes() {
        let mut state = AppState::new(Some(Sample::Standard), false);
        state.update(Event::Command(Command::Quiet), &[]);
        state.update(Event::Command(Command::Startup), &[]);
        assert_eq!(state.pending(), None);
    }
}

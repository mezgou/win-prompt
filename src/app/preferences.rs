//! Track the last acknowledged settings separately from tentative UI choices.
//! Every accepted write is immutable until its matching result arrives.

use super::connection::{Connection, Location};
use super::history::{Folder, History};
use super::{AppState, Preferences};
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
            Self::Write => "Couldn’t save preferences. Changes may be lost on exit.",
            Self::Startup => "Couldn’t change startup. Check Windows Startup Apps.",
            Self::Worker => "The local worker stopped. Restart WinPrompt to retry.",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    Read,
    Save(Box<Preferences>),
    Startup(bool),
    Inspect(u64),
    Folder(u64),
    ClearIndex,
    Rebuild { previous: Digest, next: Digest },
}

pub(crate) enum Outcome {
    Read(Result<Preferences, ReadError>, Option<bool>),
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
    force: bool,
}

impl Persistence {
    pub(super) fn persisted(&self) -> Option<&Preferences> {
        self.acknowledged.as_ref()
    }

    pub(crate) fn loading(&self) -> bool {
        self.acknowledged.is_none() && self.problem.is_none()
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
        if !matches!(self.problem, Some(Problem::Worker)) {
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
        self.acknowledged = Some(prefs.clone());
        self.force = true;
        self.problem = None;
    }

    pub(super) fn result(
        &mut self,
        outcome: Outcome,
        prefs: &mut Preferences,
        source: &mut Connection,
        history: &mut History,
    ) {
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
            (Some(Operation::Read), Outcome::Read(result, registered)) => {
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
                self.force = false;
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
            _ => self.problem = Some(Problem::Worker),
        }
    }

    pub(super) fn accepted(&mut self, operation: Operation) {
        if matches!(operation, Operation::Startup(_)) {
            self.want_startup = None;
        }
        self.sending = Some(operation);
    }
}

impl AppState {
    pub(crate) fn settled(&self) -> bool {
        self.persistence.sending.is_none() && self.pending().is_none()
    }

    pub(crate) fn pending(&self) -> Option<Operation> {
        let writes = &self.persistence;
        if self.sample.is_some() || writes.sending.is_some() {
            return None;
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
        if writes.force || writes.acknowledged.as_ref() != Some(&self.prefs) {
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

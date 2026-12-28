//! A saved V1 choice is never evidence that Windows will run this installation.

use super::{Command, Operation, Persistence, Preferences, Problem};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Registration {
    Absent,
    Enabled,
    /// Our exact command is present, but Windows does not permit it to run.
    Disabled,
    /// No command is present and Windows would block startup.
    Blocked,
    Foreign,
    #[default]
    Unreadable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartupAction {
    Check,
    Enable,
    Disable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartupResult {
    /// A read, or a stale request for which the worker cannot confirm a write.
    Observed(Registration),
    Applied(Registration),
    /// The write failed and the worker verified the original state again.
    Denied(Registration),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StartupProblem {
    Retry(StartupAction),
    Changed,
}

impl Registration {
    fn action(self) -> StartupAction {
        match self {
            Self::Absent => StartupAction::Enable,
            Self::Enabled => StartupAction::Disable,
            _ => StartupAction::Check,
        }
    }
}

impl Persistence {
    pub(crate) fn startup_command(&self) -> Option<Command> {
        if !self.writable()
            || self.problem.is_some()
            || self.want_startup.is_some()
            || matches!(self.sending, Some(Operation::Startup(_)))
        {
            return None;
        }
        Some(match self.startup_problem {
            Some(StartupProblem::Retry(action)) => Command::RetryStartup(action),
            _ => Command::Startup(self.registration.action()),
        })
    }

    /// A retry or external change may already have the result the user wants.
    /// Let them review it without toggling a working registration.
    pub(crate) fn can_recheck_startup(&self) -> bool {
        self.startup_problem.is_some()
            && self.registration.action() != StartupAction::Check
            && self.startup_command().is_some()
    }

    pub(in crate::app) fn request_startup(&mut self, command: Command) {
        let action = match command {
            Command::Startup(StartupAction::Check) if self.can_recheck_startup() => {
                StartupAction::Check
            }
            Command::Startup(action) | Command::RetryStartup(action)
                if self.startup_command() == Some(command) =>
            {
                action
            }
            _ => return,
        };
        self.want_startup = Some(action);
    }

    pub(super) fn startup_result(
        &mut self,
        action: StartupAction,
        result: StartupResult,
        prefs: &mut Preferences,
    ) -> Result<(), Problem> {
        use Registration::*;
        use StartupAction::*;
        use StartupResult::*;

        match (action, result) {
            (Enable, Applied(Enabled)) | (Disable, Applied(Absent)) => {
                prefs.startup = action == Enable;
                self.startup_problem = None;
            }
            (Enable, Denied(Absent)) | (Disable, Denied(Enabled)) => {
                self.startup_problem = Some(StartupProblem::Retry(action));
            }
            (Check, Observed(Enabled | Absent)) => self.startup_problem = None,
            (_, Observed(_)) => self.startup_problem = Some(StartupProblem::Changed),
            _ => return Err(Problem::Worker),
        }
        let (Observed(actual) | Applied(actual) | Denied(actual)) = result;
        self.registration = actual;
        Ok(())
    }

    // Keep an outstanding startup retry independent of file errors and source consent.
    pub(crate) fn warning(&self) -> Option<&'static str> {
        if let Some(problem) = self.problem {
            return Some(problem.label());
        }
        Some(match self.startup_problem? {
            StartupProblem::Retry(_) => "Couldn’t change startup. Retry or recheck startup.",
            StartupProblem::Changed => match self.registration {
                Registration::Disabled | Registration::Blocked => {
                    "Windows blocked startup. Review Startup Apps, then recheck startup."
                }
                Registration::Foreign => "Another command uses this entry. Recheck startup.",
                Registration::Unreadable => "Couldn’t read startup settings. Recheck startup.",
                _ => "Startup changed. Choose Recheck startup to confirm its current state.",
            },
        })
    }
}

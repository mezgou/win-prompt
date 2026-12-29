//! Use the same reducer pages and disclosures during a graphics outage. Only the
//! presentation differs. The worker still verifies the selected folder and CLI.

use super::{Problem, ReadError, Ui};
use crate::app::preferences::{SavedAccess, SavedHistory};
use crate::app::view::{Block, View};
use crate::app::{AppState, Binding, Command, Event, Page};
use crate::domain::usage::Digest;
use crate::render::Layout;

#[derive(Default)]
pub(super) struct Recovery {
    revision: usize,
    current: Option<Question>,
}

// A directory can be replaced at the same displayed path. Preserve the worker's
// identity as well as the exact copy the user saw until the decision arrives.
#[derive(PartialEq, Eq)]
enum Subject {
    SignIn(Binding),
    Defaults(ReadError),
    Reload(SavedAccess),
    Account(u64, Option<Binding>),
    History {
        inspection: (u64, u64),
        previous: Option<Digest>,
        selected: Option<Digest>,
    },
    Removal((u64, u64), Option<Digest>),
}

#[derive(PartialEq, Eq)]
struct Question {
    subject: Subject,
    title: &'static str,
    body: String,
    action: Option<(Command, String)>,
}

impl Question {
    fn confirmation(state: &AppState, command: Command) -> Option<Self> {
        if state.desktop.suppressed() || state.exiting || state.sample.is_some() {
            return None;
        }

        match command {
            Command::SignIn
                if state.connection.signed_out()
                    && !state.connection.signing_in()
                    && state.connection.account.active().is_none() =>
            {
                Some(Self {
                    subject: Subject::SignIn(state.connection.bound?),
                    title: "WinPrompt · Sign in with ChatGPT",
                    body: concat!(
                        "Open ChatGPT sign-in in your browser? Signing in also updates other ",
                        "clients using this Codex folder."
                    )
                    .into(),
                    action: Some((command, "Open browser".into())),
                })
            }
            Command::RecoverPreferences => {
                let Some(Problem::Read(error @ (ReadError::Invalid | ReadError::Newer))) =
                    state.persistence.problem
                else {
                    return None;
                };
                let reason = Problem::Read(error).label();
                Some(Self {
                    subject: Subject::Defaults(error),
                    title: "WinPrompt · Restore defaults",
                    body: format!(
                        "{reason}\r\n\r\nReplace saved settings with defaults? Account and \
                         history access will be off. This cannot be undone."
                    ),
                    action: Some((command, "Replace settings".into())),
                })
            }
            Command::ConfirmReload => {
                let access = state.persistence.reviewed()?;
                let (body, action) = reload_copy(access);
                Some(Self {
                    subject: Subject::Reload(access),
                    title: "WinPrompt · Reload settings",
                    body,
                    action: Some((command, action.into())),
                })
            }
            _ => None,
        }
    }

    fn tray_action(&self) -> Option<Command> {
        match self.subject {
            Subject::SignIn(_) => Some(Command::SignIn),
            Subject::Defaults(_) => Some(Command::RecoverPreferences),
            Subject::Reload(_) => Some(Command::ConfirmReload),
            _ => None,
        }
    }

    fn valid(&self, state: &AppState) -> bool {
        let fresh = match self.tray_action() {
            Some(action) => Self::confirmation(state, action),
            None => Self::new(state),
        };
        fresh.as_ref() == Some(self)
    }

    fn new(state: &AppState) -> Option<Self> {
        if !state.drawing_failed
            || state.desktop.suppressed()
            || state.sample.is_some()
            || state.exiting
        {
            return None;
        }
        let (subject, title, action, path) = match state.page {
            Page::Consent if state.may_connect() => {
                let location = state
                    .connection
                    .preview
                    .as_ref()
                    .and_then(|r| r.as_ref().ok());
                (
                    Subject::Account(state.connection.inspection(), location.map(|l| l.binding)),
                    "WinPrompt · Connect to Codex",
                    if location.is_some() {
                        Command::Grant
                    } else {
                        Command::Connect
                    },
                    location.map(|l| l.path.as_str()),
                )
            }
            Page::HistoryConsent if state.may_enable_history() => {
                let folder = state.history.preview.as_ref().and_then(|r| r.as_ref().ok());
                (
                    Subject::History {
                        inspection: state.history.inspection(),
                        previous: state.prefs.history,
                        selected: folder.map(|f| f.scope),
                    },
                    "WinPrompt · Local history",
                    if folder.is_some() {
                        Command::GrantHistory
                    } else {
                        Command::EnableHistory
                    },
                    folder.map(|f| f.path.as_str()),
                )
            }
            Page::HistoryRemoval if state.may_clear_history() => (
                Subject::Removal(state.history.inspection(), state.prefs.history),
                if state.prefs.history.is_some() {
                    "WinPrompt · Disable local history"
                } else {
                    "WinPrompt · Clear saved history data"
                },
                Command::ConfirmRemoval,
                None,
            ),
            _ => return None,
        };

        let mut paragraphs = Vec::new();
        let mut button = None;
        let mut disclosed = path.is_none();
        for block in View::new(state).details {
            match block {
                Block::Text(text) => paragraphs.push(text),
                Block::Pair(label, value) if Some(value.as_str()) == path => {
                    disclosed = !value.is_empty() && !value.chars().any(char::is_control);
                    paragraphs.push(format!("{label}\r\n{value}"));
                }
                Block::Button(command, label) if command == action => {
                    button = Some((command, label));
                }
                _ => {}
            }
        }
        if !disclosed {
            paragraphs = vec!["The selected folder could not be displayed safely.".into()];
            button = None;
        }

        Some(Self {
            subject,
            title,
            body: paragraphs.join("\r\n\r\n"),
            action: button,
        })
    }
}

fn reload_copy(access: SavedAccess) -> (String, &'static str) {
    let warning = "Unsaved changes will be lost.";
    let SavedAccess::Saved { account, history } = access else {
        return (
            format!(
                "No settings file was found. Use defaults with both data sources off?\r\n\r\n{warning}"
            ),
            "Use defaults",
        );
    };

    let account = if account {
        "WinPrompt can check your account and limits through the saved Codex installation."
    } else {
        "The Codex connection will be off."
    };
    let (history, action) = match history {
        SavedHistory::Off => ("Local history will be off.", "Reload settings"),
        SavedHistory::Paused => ("Local history will stay paused.", "Reload settings"),
        SavedHistory::Enabled => (
            "WinPrompt can read local history across accounts in the saved Codex folder.",
            "Reload settings",
        ),
        SavedHistory::Cleanup => (
            concat!(
                "Local history will be off. WinPrompt will resume removing its saved index ",
                "and key. This cannot be undone. Codex files stay unchanged."
            ),
            "Reload and clear",
        ),
    };

    (
        format!("Use saved permissions?\r\n\r\n{account}\r\n\r\n{history}\r\n\r\n{warning}"),
        action,
    )
}

impl Recovery {
    fn answer(&self, state: &AppState, revision: usize, accepted: bool) -> Option<Command> {
        let current = self.current.as_ref()?;
        if revision != self.revision || !current.valid(state) {
            return None;
        }
        if !accepted {
            return Some(Command::Collapse);
        }
        current.action.as_ref().map(|(command, _)| *command)
    }
}

pub(super) fn tip(state: &AppState) -> &'static str {
    if state.connection.signing_in() {
        if state.connection.account.active().is_none() {
            "WinPrompt · Preparing sign-in…"
        } else {
            "WinPrompt · Finish signing in in your browser."
        }
    } else if state.connection.signed_out() {
        "WinPrompt · Sign in with ChatGPT from the tray."
    } else if state.prefs.history_paused {
        "WinPrompt · Confirm the history folder from the tray."
    } else {
        "WinPrompt · Could not draw widget. Open to retry."
    }
}

impl Ui {
    pub(super) fn drawing_error(&mut self) {
        self.cancel();
        self.activate = false;
        self.retry_render = false;
        self.host.hide();
        self.renderer.hide();
        self.motion = Default::default();
        self.layout = Layout::default();
        self.view = None;
        self.text = None;
        self.hover = None;
        self.next_label = None;
        self.dispatch(Event::DrawingFailed(true));
        self.status_tip();
    }

    pub(super) fn reviewing(&self) -> bool {
        self.recovery.current.is_some()
    }

    pub(super) fn dismiss_review(&mut self) {
        if self.state.persistence.reviewing() {
            self.dispatch(Event::DismissReload);
        }
        self.recovery.current = None;
        self.host.dismiss_review();
    }

    pub(super) fn request_confirmation(&mut self, command: Command) {
        if let Some(question) = Question::confirmation(&self.state, command) {
            self.show_question(question);
        }
    }

    pub(super) fn review_consent(&mut self) {
        if let Some(current) = &self.recovery.current
            && current.tray_action().is_some()
        {
            if !current.valid(&self.state) {
                self.dismiss_review();
            }
            return;
        }

        let next = Question::new(&self.state);
        if next.is_none()
            && self.state.drawing_failed
            && matches!(
                self.state.page,
                Page::Consent | Page::HistoryConsent | Page::HistoryRemoval
            )
        {
            // A failed preference save can invalidate a pending inspection.
            // Retrying the write must not reopen that consent automatically.
            self.dismiss_review();
            self.dispatch(Event::Command(Command::Collapse));
            return;
        }
        if next == self.recovery.current {
            return;
        }
        let Some(next) = next else {
            self.dismiss_review();
            return;
        };
        self.show_question(next);
    }

    fn show_question(&mut self, next: Question) {
        // Each change, including the transition from inspection to a verified
        // folder, invalidates decisions queued by the previous set of controls.
        let action = next.action.as_ref().map(|(_, label)| label.as_str());
        if let Some(revision) = self.recovery.revision.checked_add(1)
            && self
                .host
                .review(revision, next.title, &next.body, action)
                .is_ok()
        {
            self.recovery.revision = revision;
            self.recovery.current = Some(next);
            return;
        }

        self.dismiss_review();
        self.dispatch(Event::Command(Command::Collapse));
        self.tray
            .update("WinPrompt · Could not display the confirmation.");
    }

    pub(super) fn answer_review(&mut self, revision: usize, accepted: bool) {
        let Some(command) = self.recovery.answer(&self.state, revision, accepted) else {
            return;
        };

        if let Some(action) = self
            .recovery
            .current
            .as_ref()
            .and_then(Question::tray_action)
        {
            if accepted {
                self.dispatch(Event::Command(command));
                if command == Command::RecoverPreferences {
                    self.resolve_monitor();
                    self.resample();
                }
            }
            self.dismiss_review();
            if action == Command::ConfirmReload && self.state.presentation().interactive {
                self.activate = !self.state.drawing_failed;
            }
            return;
        }

        if matches!(command, Command::Connect | Command::EnableHistory) {
            // An inspection failed. Retry only on an explicit button press.
            self.dispatch(Event::Command(command));
            return;
        }

        self.dismiss_review();
        if command != Command::Collapse {
            self.dispatch(Event::Command(command));
        }
        self.dispatch(Event::Command(Command::Collapse));
    }
}

#[cfg(test)]
mod tests;

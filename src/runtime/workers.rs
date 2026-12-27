//! Worker ownership lives outside native callbacks. Shutdown keeps pumping the UI.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::TrySendError;
use std::thread::{self, JoinHandle};

use super::mailbox::{self, Receiver, Sender};
use crate::app::preferences::{Operation, Outcome, ReadError};
use crate::app::{Event, Preferences};
use crate::platform::local::Directory;
use crate::platform::signal::Signal;
use crate::platform::startup;
use crate::storage::settings;

enum Reply {
    Preferences(Outcome),
    Stopped(bool),
}

pub(super) struct Workers {
    commands: Option<Sender<Operation>>,
    replies: Receiver<Reply>,
    local: Option<JoinHandle<()>>,
}

impl Workers {
    pub(super) fn start(directory: Directory) -> io::Result<Self> {
        Self::with_startup(directory, |change| {
            if let Some(enabled) = change {
                startup::set(enabled).ok()?;
            }
            startup::registered().ok()
        })
    }

    fn with_startup(
        directory: Directory,
        registration: impl FnMut(Option<bool>) -> Option<bool> + Send + 'static,
    ) -> io::Result<Self> {
        let (commands, inbox) = mailbox::channel(mailbox::COMMANDS)?;
        let (out, replies) = mailbox::channel(mailbox::COMPLETIONS)?;
        let local = thread::Builder::new()
            .name("WinPrompt local".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    serve(directory, inbox, &out, registration)
                }));
                out.complete(Reply::Stopped(result.is_ok()));
            })?;
        Ok(Self {
            commands: Some(commands),
            replies,
            local: Some(local),
        })
    }

    pub(super) fn signal(&self) -> &Signal {
        self.replies.signal()
    }

    pub(super) fn submit(&self, operation: Operation) -> Option<Event> {
        match self.commands.as_ref()?.try_send(operation.clone()) {
            Ok(()) => Some(Event::Accepted(operation)),
            Err(TrySendError::Full(_)) => None,
            Err(TrySendError::Disconnected(_)) => Some(Event::Completed(Outcome::Failed)),
        }
    }

    pub(super) fn drain(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        for _ in 0..8 {
            let Ok(reply) = self.replies.try_recv() else {
                return events;
            };
            match reply {
                Reply::Preferences(outcome) => events.push(Event::Completed(outcome)),
                Reply::Stopped(success) => {
                    self.commands = None;
                    let joined = self
                        .local
                        .take()
                        .is_some_and(|worker| worker.join().is_ok());
                    if !success || !joined {
                        events.push(Event::Completed(Outcome::Failed));
                    }
                }
            }
        }

        self.signal().notify();
        events
    }

    pub(super) fn shutdown(&mut self) -> bool {
        self.commands = None;
        self.local.is_none()
    }
}

fn serve(
    directory: Directory,
    inbox: Receiver<Operation>,
    out: &Sender<Reply>,
    mut registration: impl FnMut(Option<bool>) -> Option<bool>,
) {
    while let Some(operation) = inbox.recv() {
        let outcome = match operation {
            Operation::Read => Outcome::Read(load(&directory), registration(None)),
            Operation::Save(prefs) => Outcome::Saved(save(&directory, &prefs)),
            Operation::Startup(enabled) => Outcome::Startup(registration(Some(enabled))),
        };
        if !out.complete(Reply::Preferences(outcome)) {
            break;
        }
    }
}

fn load(directory: &Directory) -> Result<Preferences, ReadError> {
    match directory.read_settings() {
        Ok(Some(bytes)) => settings::decode(&bytes),
        Ok(None) => Ok(Preferences::default()),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => Err(ReadError::Invalid),
        Err(_) => Err(ReadError::Unreadable),
    }
}

fn save(directory: &Directory, prefs: &Preferences) -> bool {
    settings::encode(prefs).is_some_and(|bytes| directory.write_settings(&bytes).is_ok())
}

#[cfg(test)]
mod tests;

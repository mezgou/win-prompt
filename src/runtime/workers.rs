//! Worker ownership lives outside native callbacks. Shutdown keeps pumping the UI.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::TrySendError;
use std::thread::{self, JoinHandle};

use super::mailbox::{self, Receiver, Sender};
use super::sources;
use crate::app::Binding;
use crate::app::preferences::{Operation, Outcome, ReadError};
use crate::app::schedule::Request;
use crate::app::{Event, Preferences};
use crate::domain::account::{AccountSnapshot, Failure};
use crate::platform::local::Directory;
use crate::platform::signal::Signal;
use crate::platform::startup;
use crate::storage::settings;

enum Reply {
    Preferences(Outcome),
    Account(Request, Result<AccountSnapshot, Failure>),
    SyncStopped,
    Stopped(bool),
}

struct Query {
    request: Request,
    binding: Binding,
    cancel: Arc<AtomicBool>,
}

pub(super) struct Workers {
    commands: Option<Sender<Operation>>,
    replies: Receiver<Reply>,
    local: Option<JoinHandle<()>>,
    out: Sender<Reply>,
    queries: Option<Sender<Query>>,
    active: Option<(Request, Arc<AtomicBool>)>,
    sync: Option<JoinHandle<()>>,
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
        let terminal = out.clone();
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
            out: terminal,
            queries: None,
            active: None,
            sync: None,
        })
    }

    fn start_sync(&mut self) -> io::Result<()> {
        let (queries, inbox) = mailbox::channel(mailbox::COMMANDS)?;
        let out = self.out.clone();
        let sync = thread::Builder::new()
            .name("WinPrompt Codex".into())
            .spawn(move || {
                let _ = catch_unwind(AssertUnwindSafe(|| serve_account(inbox, &out)));
                out.complete(Reply::SyncStopped);
            })?;
        self.queries = Some(queries);
        self.sync = Some(sync);
        Ok(())
    }

    pub(super) fn idle(&self) -> bool {
        self.active.is_none()
    }

    pub(super) fn cancel_unless(&self, desired: Option<Request>) {
        if let Some((request, flag)) = &self.active
            && desired != Some(*request)
        {
            flag.store(true, Ordering::Release);
        }
    }

    /// There is only one operation in flight, including while cancellation drains.
    pub(super) fn begin(&mut self, request: Request, binding: Binding) -> bool {
        if self.queries.is_none() && self.start_sync().is_err() {
            return false;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let query = Query {
            request,
            binding,
            cancel: Arc::clone(&cancel),
        };
        if self
            .queries
            .as_ref()
            .is_some_and(|queue| queue.try_send(query).is_ok())
        {
            self.active = Some((request, cancel));
            return true;
        }
        false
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
                Reply::Account(request, result) => {
                    if self
                        .active
                        .as_ref()
                        .is_some_and(|(active, _)| *active == request)
                    {
                        self.active = None;
                    }
                    events.push(Event::Observed(request, result));
                }
                Reply::SyncStopped => {
                    self.queries = None;
                    if let Some(handle) = self.sync.take() {
                        let _ = handle.join();
                    }
                    if let Some((request, _)) = self.active.take() {
                        events.push(Event::Observed(request, Err(Failure::Transport)));
                    }
                }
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
        self.cancel_unless(None);
        self.queries = None;
        self.commands = None;
        self.local.is_none() && self.sync.is_none()
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.cancel_unless(None);
    }
}

fn serve_account(inbox: Receiver<Query>, out: &Sender<Reply>) {
    while let Some(query) = inbox.recv() {
        let result = sources::account(query.binding, query.request.action, query.cancel);
        if !out.complete(Reply::Account(query.request, result)) {
            return;
        }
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
            Operation::Inspect(_) => Outcome::Location(sources::inspect()),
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

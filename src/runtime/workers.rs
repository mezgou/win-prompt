//! Worker ownership lives outside native callbacks. Shutdown keeps pumping the UI.

mod history;
mod preferences;

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::TrySendError;
use std::thread::{self, JoinHandle};

use super::mailbox::{self, Receiver, Sender};
use super::sources;
use crate::app::Binding;
use crate::app::history::{Observation, Plan, Ticket};
use crate::app::preferences::{Operation, Outcome, ReadError};
use crate::app::schedule::Request;
use crate::app::{Event, Preferences};
use crate::domain::account::{AccountRead, Failure};
use crate::domain::usage::HistoryError;
use crate::platform::local::Directory;
use crate::platform::signal::Signal;
use crate::platform::startup;
use crate::storage::settings;

enum Reply {
    Preferences(Outcome),
    SettingsChanged(u64),
    IndexStatus(Result<bool, HistoryError>),
    Usage(Observation),
    HistoryFailed(Ticket, HistoryError),
    Account(Request, AccountRead),
    SyncStopped,
    Stopped(bool),
}

struct Job {
    generation: u64,
    operation: Operation,
}

struct Query {
    request: Request,
    binding: Binding,
    cancel: Arc<AtomicBool>,
}

pub(super) struct Workers {
    commands: Option<Sender<Job>>,
    generation: u64,
    replies: Receiver<Reply>,
    local: Option<JoinHandle<()>>,
    history: history::Control,
    out: Sender<Reply>,
    queries: Option<Sender<Query>>,
    active: Option<(Request, Arc<AtomicBool>)>,
    sync: Option<JoinHandle<()>>,
}

impl Workers {
    pub(super) fn start(directory: Directory) -> io::Result<Self> {
        #[cfg(test)]
        if super::response::active() {
            return Self::with_startup(directory, |change| {
                assert!(change.is_none());
                Some(false)
            });
        }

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
        Self::with_location(directory, registration, sources::home)
    }

    fn with_location(
        directory: Directory,
        registration: impl FnMut(Option<bool>) -> Option<bool> + Send + 'static,
        location: impl Fn() -> io::Result<PathBuf> + Send + 'static,
    ) -> io::Result<Self> {
        let history = history::Control::default();
        let shared = Arc::clone(&history.shared);
        let (commands, inbox) = mailbox::channel(mailbox::COMMANDS)?;
        let (out, replies) = mailbox::channel(mailbox::COMPLETIONS)?;
        let terminal = out.clone();
        let local = thread::Builder::new()
            .name("WinPrompt local".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    history::serve(directory, inbox, &out, &shared, registration, location)
                }));
                shared.account.set(None);
                out.complete(Reply::Stopped(matches!(result, Ok(Ok(())))));
            })?;
        Ok(Self {
            commands: Some(commands),
            generation: 0,
            history,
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

    pub(super) fn history(&mut self, plan: Option<Plan>) {
        if let Some(commands) = &self.commands {
            self.history.set(commands, self.generation, plan);
        }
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
        if !self.idle() {
            return false;
        }
        let Some(cancel) = self
            .history
            .shared
            .account
            .reserve(self.generation, binding)
        else {
            return false;
        };
        if self.queries.is_none() && self.start_sync().is_err() {
            return false;
        }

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
        let job = Job {
            generation: self.generation,
            operation: operation.clone(),
        };
        match self.commands.as_ref()?.try_send(job) {
            Ok(()) => Some(Event::Accepted(operation)),
            Err(TrySendError::Full(_)) => None,
            Err(TrySendError::Disconnected(_)) => Some(Event::Completed(Outcome::Failed)),
        }
    }

    pub(super) fn drain(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        if let Some(progress) = self.history.progress() {
            events.push(progress);
        }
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
                        events.push(Event::Observed(request, Err(Failure::Transport).into()));
                    }
                }
                Reply::HistoryFailed(ticket, error) => {
                    events.push(Event::HistoryFailed(ticket, error))
                }
                Reply::Usage(result) => events.push(Event::UsageObserved(result)),
                Reply::Preferences(outcome) => events.push(Event::Completed(outcome)),
                Reply::SettingsChanged(generation) => {
                    self.generation = generation;
                    events.push(Event::Completed(Outcome::Changed));
                }
                Reply::IndexStatus(status) => {
                    if self.commands.is_some() {
                        events.push(Event::IndexStatus(status));
                    }
                }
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
        if let Some(commands) = self.commands.take() {
            self.history.close(&commands);
        }
        self.local.is_none() && self.sync.is_none()
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn serve_account(inbox: Receiver<Query>, out: &Sender<Reply>) {
    while let Some(query) = inbox.recv() {
        let result = sources::account(query.binding, query.request.action, query.cancel)
            .unwrap_or_else(|error| Err(error).into());
        if !out.complete(Reply::Account(query.request, result)) {
            return;
        }
    }
}

#[cfg(test)]
fn load(directory: &Directory) -> Result<Preferences, ReadError> {
    preferences::decode(&directory.settings().map_err(|_| ReadError::Unreadable)?)
}

#[cfg(test)]
fn save(directory: &Directory, prefs: &Preferences) -> bool {
    settings::encode(prefs).is_some_and(|bytes| directory.write_settings(&bytes).is_ok())
}

#[cfg(test)]
mod tests;

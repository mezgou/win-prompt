//! A blocking operation on the Codex worker. The UI owns request IDs and generations.
#![forbid(unsafe_code)]

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crate::codex::{self, Budget, Pipes, Transport};
use crate::domain::account::{AccountRead, Action, Failure};
use crate::platform::process::{self, Cli, Invocation, Launch, Process, Stamp};

const REFRESH: Duration = Duration::from_secs(20);
const SIGN_IN: Duration = Duration::from_secs(5 * 60);
const GRACE: Duration = Duration::from_secs(2);

thread_local! {
    static PROBED: Cell<Option<Stamp>> = const { Cell::new(None) };
}

/// Only call after a persisted connection to this exact CLI and local home.
/// Startup failures have no RPC evidence. Once attached, return the whole
/// burst outcome even when the last account check fails.
pub(crate) fn run(
    exe: &Path,
    home: &Path,
    action: Action,
    cancelled: Arc<AtomicBool>,
) -> Result<AccountRead, Failure> {
    let duration = if action == Action::SignIn {
        SIGN_IN
    } else {
        REFRESH
    };
    let budget = Budget {
        deadline: Instant::now() + duration,
        cancelled,
    };
    budget.remaining()?;

    let _home = process::hold_directory(home).map_err(|_| Failure::HomeChanged)?;
    let cli = Cli::open(exe).map_err(|_| Failure::MissingCli)?;
    let stamp = cli.stamp();
    if PROBED.get() != Some(stamp) {
        budget.remaining()?;
        let launch = cli
            .spawn(home, Invocation::Version)
            .map_err(|_| Failure::Transport)?;
        probe(&budget, launch)?;
        PROBED.set(Some(stamp));
    }

    budget.remaining()?;
    let launch = cli
        .spawn(home, Invocation::AppServer)
        .map_err(|_| Failure::Transport)?;
    drop(cli);

    let mut connection = Connection::attach(&budget, launch)?;
    let mut read = codex::read(&mut connection.pipes, home, action, |url| {
        budget.remaining()?;
        let launched = process::open_browser(url, Arc::clone(&budget.cancelled), budget.deadline)
            .map_err(|_| Failure::SignInFailed)?;
        wait_for_browser(&budget, launched)
    });

    // Revoke late data without losing an earlier retry interval.
    if read.result.is_ok()
        && let Err(error) = budget.remaining()
    {
        read.result = Err(error);
    }
    Ok(read)
}

fn probe(budget: &Budget, launch: Launch) -> Result<(), Failure> {
    let mut connection = Connection::attach(budget, launch)?;
    if !codex::supports_cli(&connection.pipes.receive()?) {
        return Err(Failure::UnsupportedVersion);
    }

    // Never cache a version from a crashed, cancelled or forcibly stopped probe.
    let success = connection.finish();
    budget.remaining()?;
    success.then_some(()).ok_or(Failure::Transport)
}

fn wait_for_browser(budget: &Budget, launched: Receiver<bool>) -> Result<(), Failure> {
    budget
        .wait(&launched)?
        .then_some(())
        .ok_or(Failure::SignInFailed)
}

struct Connection<'a> {
    budget: &'a Budget,
    process: Option<Process>,
    pipes: Pipes<'a>,
}

impl<'a> Connection<'a> {
    fn attach(budget: &'a Budget, launch: Launch) -> Result<Self, Failure> {
        let mut connection = Self {
            budget,
            process: Some(launch.process),
            pipes: Pipes::new(budget),
        };
        connection
            .pipes
            .start(launch.input, launch.output, launch.errors)?;
        Ok(connection)
    }

    fn finish(&mut self) -> bool {
        let Some(process) = self.process.take() else {
            return true;
        };

        self.pipes.close();
        let grace = if self.budget.remaining().is_ok() {
            GRACE
        } else {
            Duration::from_millis(150)
        };
        let success = process.finish(grace);
        self.pipes.join();

        success
    }
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
#[path = "../../tests/support/account.rs"]
mod tests;

#[cfg(test)]
pub(super) use tests::{checked_read, held, with_peer};

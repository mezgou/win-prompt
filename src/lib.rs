//! Native entry point for the per-user WinPrompt process.

mod app;
mod codex;
mod domain;
mod platform;
mod render;
mod runtime;
mod storage;
mod usage;

#[cfg(test)]
#[path = "../tests/support/account_fixture.rs"]
mod account_fixture;

#[cfg(test)]
#[path = "../tests/support/history.rs"]
mod history_fixture;

#[cfg(test)]
#[path = "../tests/support/history_property.rs"]
mod history_property;

use std::process::ExitCode;

/// Run the application on the process's initial thread.
pub fn run() -> ExitCode {
    match runtime::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            platform::report(message);
            ExitCode::FAILURE
        }
    }
}

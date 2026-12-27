//! Native entry point for the per-user WinPrompt process.

mod app;
mod codex;
mod domain;
mod platform;
mod render;
mod runtime;
mod storage;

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

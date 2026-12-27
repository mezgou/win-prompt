//! Native entry point for the per-user WinPrompt process.

mod platform;

use std::process::ExitCode;

/// Run the application on the process's initial thread.
pub fn run() -> ExitCode {
    match platform::start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            platform::report(message);
            ExitCode::FAILURE
        }
    }
}

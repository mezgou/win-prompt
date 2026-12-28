pub(crate) mod local;
mod mailbox;
mod sources;
mod sync;
mod ui;
mod workers;

#[cfg(test)]
#[path = "../tests/support/response.rs"]
mod response;

use std::env;

use crate::app::view::Sample;
use crate::platform::dispatcher::Dispatcher;
use crate::platform::local::Instance;

pub(crate) fn run() -> Result<(), &'static str> {
    let _dispatcher = Dispatcher::new().map_err(|_| "Could not initialize Windows composition.")?;
    let mut args = env::args_os().skip(1);
    let sample = args
        .next()
        .is_some_and(|s| s == "--sample")
        .then(|| Sample::from_name(args.next().as_deref().and_then(|v| v.to_str())));

    // Samples never acquire a live data directory, even if a real instance exists.
    let instance = if sample.is_some() {
        None
    } else {
        let Some(instance) =
            Instance::acquire().map_err(|_| "Could not open private WinPrompt data.")?
        else {
            return Ok(());
        };
        Some(instance)
    };

    let hidden = sample.is_some() && args.next().is_some_and(|s| s == "tray-only");
    let mut ui = ui::Ui::new(sample, hidden).map_err(|_| "Could not create the WinPrompt host.")?;
    let directory = instance.as_ref().map(Instance::directory);
    ui.run(directory)
}

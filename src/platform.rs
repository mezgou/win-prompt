mod local;
mod shell;
mod window;

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::{HSTRING, w};

pub(crate) fn start() -> Result<(), &'static str> {
    // Sample processes are isolated from the user's live instance and storage.
    let sample = std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--sample");
    let _instance = if sample {
        None
    } else {
        let Some(instance) =
            local::Instance::acquire().map_err(|_| "Could not open private WinPrompt data.")?
        else {
            return Ok(());
        };
        Some(instance)
    };

    let host = window::Host::new().map_err(|_| "Could not create the WinPrompt host.")?;
    let mut tray = shell::Tray::new(host.hwnd).map_err(|_| "Could not load the WinPrompt icon.")?;
    if !tray.add() {
        return Err(
            "The notification area is unavailable. Restart WinPrompt after Explorer starts.",
        );
    }

    loop {
        match host.next()? {
            window::Event::TaskbarCreated => {
                if !tray.add() {
                    return Err("Could not restore the WinPrompt icon.");
                }
            }
            window::Event::Menu(point) => {
                if tray
                    .choose_exit(point)
                    .map_err(|_| "Could not open the tray menu.")?
                {
                    break;
                }
            }
            window::Event::Exit => break,
        }
    }
    Ok(())
}

pub(crate) fn report(message: &'static str) {
    // SAFETY: Both strings outlive this modal call on the initial thread.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("WinPrompt"),
            MB_ICONERROR | MB_OK,
        );
    }
}

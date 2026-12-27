//! Open an already verified Codex sign-in URL outside the CLI job.

use std::io;
use std::mem::DropGuard;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Instant;

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

static BUSY: AtomicBool = AtomicBool::new(false);

/// A stuck shell extension cannot block the worker deadline or spawn unbounded helpers.
pub(crate) fn open_browser(
    url: String,
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
) -> io::Result<Receiver<bool>> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let busy = DropGuard::new((), |_| BUSY.store(false, Ordering::Release));
    let (sender, receiver) = mpsc::sync_channel(1);

    let _helper = thread::Builder::new()
        .name("browser-handoff".into())
        .spawn(move || {
            let _busy = busy;
            let result = launch(&url, &cancelled, deadline);
            let _ = sender.send(result);
        })?;
    Ok(receiver)
}

fn launch(url: &str, cancelled: &AtomicBool, deadline: Instant) -> bool {
    let path: Vec<_> = url.encode_utf16().chain([0]).collect();
    let mut execute = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    // SAFETY: This temporary thread owns its apartment. Balance each successful
    // initialization on that same thread after the synchronous shell handoff.
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_err() {
            return false;
        }
        let _apartment = DropGuard::new((), |_| CoUninitialize());

        !cancelled.load(Ordering::Acquire)
            && Instant::now() < deadline
            && ShellExecuteExW(&mut execute).is_ok()
    }
}

//! Use only disposable test threads on a private desktop. No switch rights.

use std::mem::DropGuard;
use std::thread;

use windows::Win32::System::Com::CoCreateGuid;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, CreateDesktopW, DESKTOP_CREATEMENU, DESKTOP_CREATEWINDOW, DESKTOP_ENUMERATE,
    DESKTOP_READOBJECTS, DESKTOP_WRITEOBJECTS, GetThreadDesktop, HDESK, OpenDesktopW,
    SetThreadDesktop,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::{HSTRING, PCWSTR, Result};

const PREFIX: &str = "WinPrompt.Automation.";
const ACCESS: u32 = DESKTOP_CREATEWINDOW.0
    | DESKTOP_CREATEMENU.0
    | DESKTOP_ENUMERATE.0
    | DESKTOP_READOBJECTS.0
    | DESKTOP_WRITEOBJECTS.0;

pub(crate) fn create(run: impl FnOnce(String) -> Result<()> + Send) -> Result<()> {
    // SAFETY: The system creates a fresh GUID without requiring a COM apartment.
    let name = format!("{PREFIX}{:?}", unsafe { CoCreateGuid()? });
    let text = HSTRING::from(&name);

    // SAFETY: The static access mask excludes switching desktops. Use default
    // security, no inherited handles and a NUL-terminated, unique test name.
    let (previous, desktop) = unsafe {
        let previous = GetThreadDesktop(GetCurrentThreadId())?;
        let desktop = CreateDesktopW(
            &text,
            PCWSTR::null(),
            None,
            Default::default(),
            ACCESS,
            None,
        )?;
        (previous, desktop)
    };
    let desktop = DropGuard::new(desktop, close);

    // SAFETY: Restore the test runner's original desktop before creating any
    // windows or COM objects. GetThreadDesktop returned a borrowed handle.
    unsafe { SetThreadDesktop(previous)? };
    worker(*desktop, move || run(name))
}

pub(crate) fn join(name: &str, run: impl FnOnce() -> Result<()> + Send) -> Result<()> {
    assert!(name.starts_with(PREFIX));
    // SAFETY: This client opens only the private desktop named by the fixture.
    // The UTF-16 name lives through the call and no handle is inheritable.
    let desktop = unsafe { OpenDesktopW(&HSTRING::from(name), Default::default(), false, ACCESS)? };
    let desktop = DropGuard::new(desktop, close);

    worker(*desktop, run)
}

fn worker(desktop: HDESK, run: impl FnOnce() -> Result<()> + Send) -> Result<()> {
    let handle = desktop.0 as usize;

    thread::scope(|scope| {
        scope
            .spawn(move || {
                // SAFETY: This fresh thread owns no HWND or hooks. The caller retains
                // the private desktop handle until this entire thread has exited.
                unsafe { SetThreadDesktop(HDESK(handle as _))? };
                run()
            })
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn close(desktop: HDESK) {
    // SAFETY: All worker threads have exited. Only the test's owned handle is released.
    let _ = unsafe { CloseDesktop(desktop) };
}

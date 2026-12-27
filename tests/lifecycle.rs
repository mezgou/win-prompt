//! Run explicitly on a Windows desktop with Explorer.

use std::mem::DropGuard;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use windows::core::{PCWSTR, w};

fn find(pid: u32, class: PCWSTR) -> Option<HWND> {
    let mut previous = None;

    // SAFETY: class is a static window class. This read-only enumeration
    // returns only windows owned by our still-running test process.
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, previous, class, None) {
            let mut owner = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            if owner == pid {
                return Some(hwnd);
            }
            previous = Some(hwnd);
        }
    }
    None
}

#[test]
#[ignore = "requires an interactive Windows 11 session with Explorer"]
fn registers_and_removes_a_real_tray_icon() {
    let process = Command::new(env!("CARGO_BIN_EXE_win-prompt"))
        .arg("--sample")
        .spawn()
        .unwrap();
    let mut process = DropGuard::new(process, |mut child| {
        let _ = child.kill();
        let _ = child.wait();
    });

    let start = Instant::now();
    let icon = loop {
        assert!(start.elapsed() < Duration::from_secs(10), "missing tray");
        assert!(process.try_wait().unwrap().is_none());
        if let Some(hwnd) = find(process.id(), w!("WinPrompt.Host")) {
            let icon = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: hwnd,
                uID: 1,
                ..Default::default()
            };
            // SAFETY: Explorer reads a complete, stack-owned icon identifier.
            if unsafe { Shell_NotifyIconGetRect(&icon) }.is_ok() {
                break icon;
            }
        }
        thread::sleep(Duration::from_millis(5));
    };
    println!("Tray reported by Explorer after {:?}", start.elapsed());

    // SAFETY: WM_CLOSE carries no pointers and targets only our test host.
    unsafe { PostMessageW(Some(icon.hWnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
    let start = Instant::now();
    while process.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(5), "did not exit");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(process.wait().unwrap().success());

    // SAFETY: The shell looks up the old handle value without dereferencing it.
    assert!(unsafe { Shell_NotifyIconGetRect(&icon) }.is_err());
}

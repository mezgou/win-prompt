//! Native launch and message probes for the isolated UI workload.

use std::env;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG,
    SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_CLOSE, WM_NULL,
};
use windows::core::{PCWSTR, w};

use crate::platform::process::{Launch, configure, job};

pub(crate) const WORKER: &str = "WINPROMPT_TEST_RESPONSE";

pub(crate) fn launch(home: &Path, test: &str, run: usize) -> (Launch, u32) {
    let profile = home.parent().unwrap().join("profile");
    let mut command = configure(
        Command::new(env::current_exe().unwrap()),
        home,
        &profile,
        &profile.join(r"AppData\Local"),
        &profile.join(r"AppData\Roaming"),
    )
    .unwrap();
    command.env(WORKER, run.to_string()).args([
        "--ignored",
        "--exact",
        "--nocapture",
        "--test-threads=1",
        test,
    ]);

    let launch = job::spawn(command).unwrap();
    let pid = launch.process.child.id();
    (launch, pid)
}

pub(crate) struct Tray {
    pid: u32,
    icon: NOTIFYICONIDENTIFIER,
}

fn ours(hwnd: HWND, pid: u32) -> bool {
    let mut owner = 0;
    // SAFETY: Read a borrowed window identity into a live local.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) != 0 && owner == pid }
}

fn find(pid: u32, class: PCWSTR) -> Option<HWND> {
    let mut previous = None;
    // SAFETY: The class name is static. Only this test process's windows
    // are returned. We retain the process handle throughout the measurement.
    while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, class, None) } {
        if ours(hwnd, pid) {
            return Some(hwnd);
        }
        previous = Some(hwnd);
    }
    None
}

impl Tray {
    pub(crate) fn wait(pid: u32, start: Instant) -> Self {
        loop {
            assert!(start.elapsed() < Duration::from_secs(5), "tray unavailable");
            if let Some(hwnd) = find(pid, w!("WinPrompt.Host")) {
                let icon = NOTIFYICONIDENTIFIER {
                    cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                    hWnd: hwnd,
                    uID: 1,
                    ..Default::default()
                };
                // SAFETY: Explorer reads a complete, stack-owned icon identifier.
                if unsafe { Shell_NotifyIconGetRect(&icon) }.is_ok() {
                    return Self { pid, icon };
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub(crate) fn pulse(&self) -> Duration {
        let hwnd = self.icon.hWnd;
        assert!(ours(hwnd, self.pid));
        let start = Instant::now();
        // SAFETY: The target belongs to our live child. WM_NULL carries no
        // payload and this cross-process send has a finite timeout.
        let result = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                2_000,
                None,
            )
        };
        let latency = start.elapsed();
        assert_ne!(result.0, 0, "UI did not respond");
        latency
    }

    pub(crate) fn check_hidden(&self) {
        let widget = find(self.pid, w!("WinPrompt.Widget")).unwrap();
        // SAFETY: Query only our test widget without changing visibility or focus.
        assert!(!unsafe { IsWindowVisible(widget) }.as_bool());
    }

    pub(crate) fn close(&self) -> bool {
        let hwnd = self.icon.hWnd;
        // SAFETY: WM_CLOSE carries no pointers. Recheck the process before
        // targeting the host created by this trial.
        ours(hwnd, self.pid)
            && unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok()
    }

    pub(crate) fn removed(&self) -> bool {
        // SAFETY: Shell performs a lookup with the old window identity only.
        unsafe { Shell_NotifyIconGetRect(&self.icon) }.is_err()
    }
}

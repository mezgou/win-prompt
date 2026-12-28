use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::Shell::{NIN_SELECT, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    PostMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_APP,
    WM_CLOSE, WM_KEYDOWN, WM_NULL,
};
use windows::core::{PCWSTR, w};

use super::metrics::Snapshot;

const TRAY: u32 = WM_APP + 1;
const ICON: u32 = 1;

pub(super) struct Sample {
    child: Child,
    host: HWND,
    widget: HWND,
    pub(super) tray_ms: f64,
}

impl Sample {
    pub(super) fn launch(hidden: bool) -> Self {
        let path = env!("CARGO_BIN_EXE_win-prompt");
        let mut command = Command::new(path);
        command.args(["--sample", "standard"]);
        if hidden {
            command.arg("tray-only");
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let start = Instant::now();
        let mut sample = Self {
            child: command.spawn().unwrap(),
            host: HWND::default(),
            widget: HWND::default(),
            tray_ms: 0.0,
        };
        sample.host = sample.until("missing host", || sample.find(w!("WinPrompt.Host")));
        sample.until("tray missing in Explorer", || {
            sample.has_icon().then_some(())
        });
        sample.check_host();
        sample.tray_ms = start.elapsed().as_secs_f64() * 1_000.0;
        sample.widget = sample.until("missing widget", || sample.find(w!("WinPrompt.Widget")));
        sample.until("wrong widget visibility", || {
            (sample.bounds().is_none() == hidden).then_some(())
        });
        sample
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.child.as_raw_handle())
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        self.wait(Duration::ZERO);
        Snapshot::read(self.handle(), self.child.id())
    }

    /// Wait on the process itself. Do not send periodic probes during an idle run.
    pub(super) fn wait(&self, duration: Duration) {
        let deadline = Instant::now() + duration;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let millis = u32::try_from(remaining.as_nanos().div_ceil(1_000_000)).unwrap();
            // SAFETY: The child continues to own the borrowed synchronization handle.
            let result = unsafe { WaitForSingleObject(self.handle(), millis) };
            assert_eq!(result, WAIT_TIMEOUT, "sample exited early or wait failed");
            if Instant::now() >= deadline {
                return;
            }
        }
    }

    fn until<T>(&self, failure: &str, mut check: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            self.wait(Duration::ZERO);
            if let Some(value) = check() {
                return value;
            }
            assert!(start.elapsed() < Duration::from_secs(8), "{failure}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn owns(&self, window: HWND) -> bool {
        let mut pid = 0;
        // SAFETY: Windows fills this PID for a valid window and fails on stale handles.
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        pid == self.child.id()
    }

    fn find(&self, class: PCWSTR) -> Option<HWND> {
        let mut previous = None;
        // SAFETY: Only null-terminated static class names are passed. Filter every
        // returned top-level HWND by the live child's PID before retaining it.
        while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, class, None) } {
            if self.owns(hwnd) {
                return Some(hwnd);
            }
            previous = Some(hwnd);
        }
        None
    }

    fn has_icon(&self) -> bool {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.host,
            uID: ICON,
            ..Default::default()
        };
        // SAFETY: Explorer reads this complete stack-owned icon identifier during the call.
        unsafe { Shell_NotifyIconGetRect(&id) }.is_ok()
    }

    fn check_host(&self) {
        assert!(self.owns(self.host));
        // SAFETY: WM_NULL has no payload and the test host can process it without
        // opening the widget. Require an actual message reply after icon registration.
        let reply = unsafe {
            SendMessageTimeoutW(
                self.host,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                5_000,
                None,
            )
        };
        assert_ne!(reply.0, 0, "tray host is not responding");
    }

    pub(super) fn bounds(&self) -> Option<RECT> {
        assert!(self.owns(self.widget));
        let mut bounds = RECT::default();
        // SAFETY: Only our own widget is queried. Windows writes to a live local rectangle.
        unsafe {
            if !IsWindowVisible(self.widget).as_bool() || IsIconic(self.widget).as_bool() {
                return None;
            }
            GetWindowRect(self.widget, &mut bounds).unwrap();
        }
        assert!(bounds.right > bounds.left && bounds.bottom > bounds.top);
        Some(bounds)
    }

    fn post(&self, window: HWND, message: u32, word: usize, long: isize) {
        self.wait(Duration::ZERO);
        assert!(self.owns(window), "refusing to address an unrelated HWND");
        // SAFETY: Only scalar arguments go to our live sample. No global input or
        // foreground manipulation is used by this test process.
        unsafe { PostMessageW(Some(window), message, WPARAM(word), LPARAM(long)) }.unwrap();
    }

    pub(super) fn compact(&self) -> RECT {
        self.post(self.widget, WM_KEYDOWN, VK_ESCAPE.0.into(), 1);
        self.wait(Duration::from_millis(300));
        let rect = self.bounds().expect("expected compact sample");
        assert!(
            (rect.bottom - rect.top) * 2 < rect.right - rect.left,
            "expected compact geometry"
        );
        rect
    }

    /// Upper bound to observing the first different HWND height, including polling delay.
    pub(super) fn resize(&self, expand: bool) -> f64 {
        let before = self.bounds().expect("sample must stay visible");
        let start = Instant::now();
        if expand {
            self.post(self.host, TRAY, 0, ((ICON << 16) | NIN_SELECT) as isize);
        } else {
            self.post(self.widget, WM_KEYDOWN, VK_ESCAPE.0.into(), 1);
        }

        self.until("widget geometry did not change", || {
            let rect = self.bounds()?;
            let delta = (rect.bottom - rect.top) - (before.bottom - before.top);
            (if expand { delta > 0 } else { delta < 0 }).then_some(())
        });
        start.elapsed().as_secs_f64() * 1_000.0
    }

    pub(super) fn transition(&self, expand: bool) -> f64 {
        let elapsed_ms = self.resize(expand);
        self.wait(Duration::from_millis(250));
        elapsed_ms
    }

    pub(super) fn close(mut self) {
        self.post(self.host, WM_CLOSE, 0, 0);
        // SAFETY: The wait borrows the handle of this one child until it exits.
        let result = unsafe { WaitForSingleObject(self.handle(), 5_000) };
        assert_eq!(result, WAIT_OBJECT_0, "graceful sample exit timed out");
        let status = self.child.wait().unwrap();
        assert!(status.success(), "sample failed on exit with {status}");
        assert!(!self.has_icon(), "stale notification area icon");
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            // A failed measurement can only terminate its own disposable sample.
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

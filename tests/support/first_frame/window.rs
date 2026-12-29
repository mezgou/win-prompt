//! Only post scalar messages to the two HWNDs owned by the live test UI.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DKGRAY_BRUSH, FillRect, GRAY_BRUSH, GdiFlush, GetDC, GetStockObject, HBRUSH, ReleaseDC,
    UpdateWindow,
};
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId};
use windows::Win32::System::SystemServices::SS_GRAYRECT;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::WC_STATICW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LEFT, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetCursorPos, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, PostMessageW, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_KEYDOWN,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE, WindowFromPoint,
};
use windows::core::PCWSTR;

use super::clock;
use crate::platform::window::NIN_KEYSELECT;

#[derive(Clone, Copy)]
pub(super) struct Widget {
    host: usize,
    widget: usize,
    thread: u32,
}

impl Widget {
    pub(super) fn new(host: HWND, widget: HWND) -> Self {
        let mut session = 0;
        // SAFETY: Query only this process's session and the active console number.
        unsafe {
            ProcessIdToSessionId(std::process::id(), &mut session).unwrap();
            assert!(
                session == WTSGetActiveConsoleSessionId(),
                "use the local console"
            );
        }
        Self {
            host: host.0 as usize,
            widget: widget.0 as usize,
            // SAFETY: Called on the UI thread before starting the observer.
            thread: unsafe { GetCurrentThreadId() },
        }
    }

    fn owned(self, handle: usize) -> Option<HWND> {
        let hwnd = HWND(handle as _);
        let mut pid = 0;
        // SAFETY: Only a local PID output is borrowed. Stale handles fail the check.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        (thread == self.thread && pid == std::process::id()).then_some(hwnd)
    }

    pub(super) fn close(self) {
        if let Some(host) = self.owned(self.host) {
            // SAFETY: Best-effort cleanup of this test's host, including on panic.
            let _ = unsafe { PostMessageW(Some(host), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }

    pub(super) fn reset(self) -> u64 {
        let host = self.owned(self.host).unwrap();
        let start = clock::now();
        // SAFETY: A keyboard tray activation restores the Account cue on our own widget.
        unsafe {
            PostMessageW(
                Some(host),
                WM_APP + 1,
                WPARAM(0),
                LPARAM((1 << 16) | NIN_KEYSELECT as isize),
            )
        }
        .unwrap();
        start
    }

    pub(super) fn key(self, tab: bool) -> u64 {
        let window = self.owned(self.widget).unwrap();
        let key = if tab { VK_TAB } else { VK_LEFT };
        let start = clock::now();
        // SAFETY: No injected global input. The identified widget receives one key message.
        unsafe { PostMessageW(Some(window), WM_KEYDOWN, WPARAM(key.0.into()), LPARAM(1)) }.unwrap();
        start
    }

    pub(super) fn bounds(self) -> RECT {
        let hwnd = self.owned(self.widget).unwrap();
        let mut bounds = RECT::default();
        // SAFETY: The HWND belongs to the test STA. Windows fills only the local RECT.
        unsafe {
            assert_eq!(GetDpiForWindow(hwnd), 96, "use a 100% primary display");
            assert!(IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool());
            GetWindowRect(hwnd, &mut bounds).unwrap();
        }
        bounds
    }

    pub(super) fn check(self, bounds: RECT) {
        let hwnd = self.owned(self.widget).unwrap();
        // The indexing notice disappears from the bottom when the import completes.
        // Both sample strips are anchored to the fixed header at the top.
        let current = self.bounds();
        assert!(
            current.left == bounds.left
                && current.top == bounds.top
                && current.right == bounds.right
                && current.bottom >= bounds.top + 60,
            "header moved"
        );
        let mut pointer = POINT::default();
        // SAFETY: Both points are in the test header. Check occlusion without querying titles.
        unsafe {
            GetCursorPos(&mut pointer).unwrap();
            assert!(
                pointer.x < bounds.left
                    || pointer.x >= bounds.right
                    || pointer.y < bounds.top
                    || pointer.y >= bounds.bottom,
                "move pointer off widget"
            );
            for (x, y) in [
                (bounds.left + 63, bounds.top + 16),
                (bounds.right - 38, bounds.top + 19),
            ] {
                assert!(WindowFromPoint(POINT { x, y }) == hwnd, "covered header");
            }
        }
    }
}

pub(super) struct Background {
    window: HWND,
    width: i32,
    moving: bool,
    position: i32,
    last: Instant,
}

impl Background {
    pub(super) fn new(bounds: RECT, moving: bool) -> Self {
        let width = bounds.right - bounds.left + 16;
        // SAFETY: The observer owns a nonactivating system control behind the
        // topmost widget. A small margin keeps the moving bar visible outside it.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                WC_STATICW,
                PCWSTR::null(),
                WS_POPUP | WS_VISIBLE | WINDOW_STYLE(SS_GRAYRECT.0),
                bounds.left - 8,
                bounds.top - 8,
                width,
                bounds.bottom - bounds.top + 16,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        // SAFETY: Paint the new window on its owning thread before sampling.
        unsafe { UpdateWindow(window) }.ok().unwrap();
        Self {
            window,
            width,
            moving,
            position: 0,
            last: Instant::now(),
        }
    }

    pub(super) fn step(&mut self) {
        if !self.moving || self.last.elapsed() < Duration::from_millis(16) {
            return;
        }
        self.last = Instant::now();
        let next = (self.position + 6) % (self.width - 30);
        // SAFETY: Borrow and release our control's DC on the creating thread.
        // The system owns both stock brushes. Each rectangle is copied synchronously.
        unsafe {
            let dc = GetDC(Some(self.window));
            assert!(!dc.is_invalid());
            let mut ok = true;
            for (left, brush) in [(self.position, GRAY_BRUSH), (next, DKGRAY_BRUSH)] {
                let rect = RECT {
                    left,
                    top: 0,
                    right: left + 30,
                    bottom: 160,
                };
                ok &= FillRect(dc, &rect, HBRUSH(GetStockObject(brush).0)) != 0;
            }
            ok &= GdiFlush().as_bool();
            assert!(ReleaseDC(Some(self.window), dc) != 0 && ok);
        }
        self.position = next;
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        // SAFETY: Destroy only the observer's own window before its thread exits.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

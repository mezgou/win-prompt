//! Observe desktop context on native events. No polling and no window titles or process paths.

mod explorer;
mod hooks;

use std::mem::size_of;
use std::process;
use std::ptr;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect, MonitorFromWindow};
use windows::Win32::UI::Shell::{
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, IsZoomed, WS_CAPTION,
};
use windows_core::Result;

use self::explorer::Explorer;
use self::hooks::Hooks;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Observation {
    pub(crate) desktop: bool,
    pub(crate) fullscreen: bool,
    pub(crate) presenting: bool,
    pub(crate) external_change: bool,
}

pub(crate) struct DesktopObserver {
    hooks: Hooks,
    explorer: Explorer,
    context: Context,
}

impl DesktopObserver {
    /// Install one observer per UI thread. The host must outlive the observer and dispatch
    /// its private message to a deferred resample, outside the window procedure.
    pub(crate) fn new(host: HWND, message: u32) -> Result<Self> {
        let hooks = Hooks::new(host, message)?;
        let explorer = Explorer::new(hooks.signal());

        Ok(Self {
            hooks,
            explorer,
            context: Context::default(),
        })
    }

    /// Use the entire widget monitor in physical pixels, including the taskbar.
    pub(crate) fn resample(&mut self, monitor: RECT) -> Observation {
        self.hooks.acknowledge();
        self.explorer.reconcile();

        // SAFETY: Both are read-only snapshots, with no input pointers. Foreground can
        // change or disappear before we validate it, including during shell restart.
        let (foreground, notification) = unsafe {
            (
                Window::identify(GetForegroundWindow()),
                SHQueryUserNotificationState().ok(),
            )
        };
        let presenting = notification == Some(QUNS_PRESENTATION_MODE);
        let exclusive = notification == Some(QUNS_RUNNING_D3D_FULL_SCREEN);

        let Some(window) = foreground else {
            return self.context.unchanged(presenting);
        };
        if window.process == process::id() {
            self.hooks.track(None);
            self.context.own = true;
            return self.context.unchanged(presenting);
        }

        let desktop = self.explorer.matches(window);
        self.hooks.track((!desktop).then_some(window));
        let fullscreen = !desktop && covers_monitor(window.hwnd(), &monitor, exclusive);
        self.context
            .external(window, desktop, fullscreen, presenting)
    }

    /// Invalidate Explorer-owned handles when the shell broadcasts TaskbarCreated.
    pub(crate) fn explorer_restarted(&mut self) {
        self.explorer.invalidate();
        self.explorer.reconcile();
    }
}

#[derive(Default)]
struct Context {
    previous: Option<Window>,
    own: bool,
    desktop: bool,
    fullscreen: bool,
}

impl Context {
    fn unchanged(&self, presenting: bool) -> Observation {
        Observation {
            desktop: self.desktop,
            fullscreen: self.fullscreen,
            presenting,
            external_change: false,
        }
    }

    fn external(
        &mut self,
        window: Window,
        desktop: bool,
        fullscreen: bool,
        presenting: bool,
    ) -> Observation {
        let external_change = self.own || self.previous.is_some_and(|last| last != window);
        self.previous = Some(window);
        self.own = false;
        self.desktop = desktop;
        self.fullscreen = fullscreen;

        Observation {
            external_change,
            ..self.unchanged(presenting)
        }
    }
}

/// Non-owning identity for a single observation. Validate cached values again before use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    address: isize,
    process: u32,
    thread: u32,
}

impl Window {
    fn identify(hwnd: HWND) -> Option<Self> {
        if hwnd.is_invalid() {
            return None;
        }

        let mut process = 0;
        // SAFETY: Windows writes the PID into our live integer for a valid window.
        // Destroyed handles return zero, which must never become a global hook filter.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
        (thread != 0 && process != 0).then_some(Self {
            address: hwnd.0 as isize,
            process,
            thread,
        })
    }

    fn hwnd(self) -> HWND {
        HWND(self.address as *mut _)
    }
}

fn covers_monitor(hwnd: HWND, monitor: &RECT, exclusive: bool) -> bool {
    let mut cloaked = 0_u32;
    // SAFETY: The visibility queries need only the borrowed HWND. DWMWA_CLOAKED
    // writes a DWORD to the correctly sized stack slot while this call runs.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }

        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            ptr::from_mut(&mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return false;
        }
    }

    // Exclusive mode is a shell-wide hint. Do not hide a widget on another display.
    if exclusive {
        // SAFETY: The supplied full-monitor rectangle lives through the lookup. Neither
        // borrowed HMONITOR is retained after the two lookups.
        unsafe {
            let display = MonitorFromRect(monitor, MONITOR_DEFAULTTONULL);
            if !display.is_invalid() && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) == display {
                return true;
            }
        }
    }

    let mut bounds = RECT::default();
    // SAFETY: DWM writes a physical RECT. The fallback uses the caller's per-monitor
    // awareness. Every API here only observes the foreground HWND and handles its loss.
    unsafe {
        if IsZoomed(hwnd).as_bool()
            && (GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0) == WS_CAPTION.0
        {
            return false;
        }

        let frame = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            ptr::from_mut(&mut bounds).cast(),
            size_of::<RECT>() as u32,
        );
        if frame.is_err() && GetWindowRect(hwnd, &mut bounds).is_err() {
            return false;
        }
    }

    covers(&bounds, monitor)
}

fn covers(bounds: &RECT, monitor: &RECT) -> bool {
    monitor.left < monitor.right
        && monitor.top < monitor.bottom
        && bounds.left <= monitor.left
        && bounds.top <= monitor.top
        && bounds.right >= monitor.right
        && bounds.bottom >= monitor.bottom
}

#[cfg(test)]
mod tests;

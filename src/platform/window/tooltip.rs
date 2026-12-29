//! A passive common control owned only for the duration of a Compact hover.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Controls::{
    ICC_BAR_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, TOOLTIPS_CLASSW, TTF_IDISHWND,
    TTF_TRACK, TTF_TRANSPARENT, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE,
    TTM_TRACKPOSITION, TTS_ALWAYSTIP, TTS_NOANIMATE, TTS_NOFADE, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, PWSTR};

use super::Host;

pub(super) struct Tooltip {
    hwnd: HWND,
    text: Vec<u16>,
}

impl Host {
    pub(crate) fn show_tooltip(&mut self, point: POINT, text: &str) {
        if self.tooltip.is_none()
            && let Some((bounds, ..)) = self.placement
        {
            self.tooltip = Tooltip::show(self.widget(), point, bounds.right - bounds.left, text);
        }
    }

    pub(crate) fn dismiss_tooltip(&mut self) {
        self.tooltip = None;
    }
}

impl Tooltip {
    fn show(owner: HWND, point: POINT, width: i32, text: &str) -> Option<Self> {
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        };
        let style = WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX | TTS_NOANIMATE | TTS_NOFADE);
        // SAFETY: Both HWNDs belong to this STA. Host drops the tooltip before
        // its owner. Messages consume the stack tool info synchronously and
        // the terminated text allocation stays alive through DestroyWindow.
        unsafe {
            if !InitCommonControlsEx(&controls).as_bool() {
                return None;
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                TOOLTIPS_CLASSW,
                PCWSTR::null(),
                WS_POPUP | style,
                0,
                0,
                0,
                0,
                Some(owner),
                None,
                None,
                None,
            )
            .ok()?;
            let mut tip = Self {
                hwnd,
                text: text.encode_utf16().chain([0]).collect(),
            };
            let tool = TTTOOLINFOW {
                cbSize: size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_IDISHWND | TTF_TRACK | TTF_TRANSPARENT,
                hwnd: owner,
                uId: owner.0 as usize,
                lpszText: PWSTR(tip.text.as_mut_ptr()),
                ..Default::default()
            };
            let info = LPARAM(std::ptr::from_ref(&tool) as isize);
            if SendMessageW(hwnd, TTM_ADDTOOLW, None, Some(info)).0 == 0 {
                return None;
            }
            SendMessageW(hwnd, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(width as isize)));
            // Screen coordinates are signed 16-bit words. Let Windows choose
            // the side of the tool so the popup stays on the monitor.
            let xy = (point.y << 16) | (point.x & 0xffff);
            SendMessageW(hwnd, TTM_TRACKPOSITION, None, Some(LPARAM(xy as isize)));
            SendMessageW(hwnd, TTM_TRACKACTIVATE, Some(WPARAM(1)), Some(info));
            Some(tip)
        }
    }
}

impl Drop for Tooltip {
    fn drop(&mut self) {
        // SAFETY: The widget STA owns this popup. No callback borrows Host.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

//! Windows delivers a pan gesture instead of the corresponding emulated mouse drag.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT};
use windows::Win32::UI::Input::Touch::{
    CloseGestureInfoHandle, GESTURECONFIG, GESTUREINFO, GID_PAN, GetGestureInfo, HGESTUREINFO,
    SetGestureConfig,
};
use windows::Win32::UI::WindowsAndMessaging::{GF_BEGIN, GF_END};

use super::{Event, post};

// WinUser.h gesture flags are macros absent from the Windows metadata.
const GC_PAN: u32 = 1;
const GC_PAN_WITH_SINGLE_FINGER_VERTICALLY: u32 = 2;

thread_local! {
    static LAST_Y:Cell<Option<i16>>=const{Cell::new(None)};
}

pub(super) fn configure(hwnd: HWND, enabled: bool) {
    LAST_Y.set(None);
    let config = GESTURECONFIG {
        dwID: GID_PAN,
        dwWant: if enabled {
            GC_PAN | GC_PAN_WITH_SINGLE_FINGER_VERTICALLY
        } else {
            0
        },
        dwBlock: if enabled { 0 } else { GC_PAN },
    };

    // SAFETY: Windows copies one properly sized configuration for our live widget HWND.
    // Keyboard and wheel scrolling remain available if touch is unsupported.
    let _ = unsafe { SetGestureConfig(hwnd, 0, &[config], size_of::<GESTURECONFIG>() as u32) };
}

pub(super) fn pan(hwnd: HWND, lp: LPARAM) -> Option<LRESULT> {
    let handle = HGESTUREINFO(lp.0 as _);
    let mut info = GESTUREINFO {
        cbSize: size_of::<GESTUREINFO>() as u32,
        ..Default::default()
    };

    // SAFETY: WM_GESTURE supplies the borrowed handle. Consume and close it only
    // for a valid pan on this window. All other messages go to DefWindowProcW.
    unsafe {
        GetGestureInfo(handle, &mut info).ok()?;
        if info.dwID != GID_PAN.0 || info.hwndTarget != hwnd {
            return None;
        }
        let _ = CloseGestureInfoHandle(handle);
    }

    let y = info.ptsLocation.y;
    let last = LAST_Y.replace((info.dwFlags & GF_END == 0).then_some(y));
    if info.dwFlags & GF_BEGIN != 0 {
        return Some(post(Event::Cancel));
    }
    let pixels = last.map_or(0, |previous| i32::from(previous) - i32::from(y));
    Some(post(Event::Pan(pixels)))
}

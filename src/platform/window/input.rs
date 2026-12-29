use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::Controls::{HOVER_DEFAULT, WM_MOUSEHOVER, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_APPS,
    VK_DOWN, VK_END, VK_ESCAPE, VK_F10, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MA_ACTIVATE, MA_NOACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CONTEXTMENU, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SYSKEYDOWN,
};

use super::{Event, Host, INTERACTIVE, Key, Pointer, post};

impl Host {
    pub(crate) fn track_pointer(&self, hover: bool) {
        // SAFETY: Windows copies the one-shot request for this STA's live
        // widget. If tracking fails, explicit activation is still available.
        let _ = unsafe {
            TrackMouseEvent(&mut TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: if hover {
                    TME_LEAVE | TME_HOVER
                } else {
                    TME_LEAVE
                },
                hwndTrack: self.widget(),
                dwHoverTime: HOVER_DEFAULT,
            })
        };
    }
}

pub(super) fn unpack(word: usize) -> POINT {
    POINT {
        x: word as i16 as i32,
        y: (word >> 16) as i16 as i32,
    }
}

pub(super) fn translate(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let event = match msg {
        WM_MOUSEACTIVATE => {
            let code = if INTERACTIVE.get() {
                MA_ACTIVATE
            } else {
                MA_NOACTIVATE
            };
            return Some(LRESULT(code as isize));
        }
        WM_CONTEXTMENU => Event::Menu(unpack(lp.0 as usize)),
        WM_CANCELMODE | WM_CAPTURECHANGED => Event::Cancel,
        WM_MOUSELEAVE => Event::Leave,
        WM_MOUSEWHEEL => Event::Wheel((wp.0 >> 16) as i16),
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_MOUSEHOVER => {
            let action = match msg {
                WM_LBUTTONDOWN => Pointer::Down,
                WM_LBUTTONUP => Pointer::Up,
                WM_MOUSEHOVER => Pointer::Hover,
                _ => Pointer::Move {
                    left_down: wp.0 & MK_LBUTTON.0 as usize != 0,
                },
            };
            let mut point = unpack(lp.0 as usize);

            // SAFETY: The recipient HWND is live. Windows updates the local point in place.
            if !unsafe { ClientToScreen(hwnd, &mut point) }.as_bool() {
                return Some(post(Event::Cancel));
            }
            Event::Pointer(action, point)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // SAFETY: Read the current UI thread's key state for this message.
            let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
            match VIRTUAL_KEY(wp.0 as u16) {
                VK_TAB => Event::Key(Key::Tab(!shift)),
                VK_RETURN | VK_SPACE if lp.0 & (1 << 30) == 0 => Event::Key(Key::Invoke),
                VK_ESCAPE => Event::Key(Key::Escape),
                VK_PRIOR => Event::Key(Key::Page(false)),
                VK_NEXT => Event::Key(Key::Page(true)),
                VK_HOME => Event::Key(Key::Edge(false)),
                VK_END => Event::Key(Key::Edge(true)),
                VK_DOWN | VK_RIGHT => Event::Key(Key::Arrow(true)),
                VK_UP | VK_LEFT => Event::Key(Key::Arrow(false)),
                VK_F10 if shift => Event::Menu(POINT { x: -1, y: -1 }),
                VK_APPS => Event::Menu(POINT { x: -1, y: -1 }),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(post(event))
}

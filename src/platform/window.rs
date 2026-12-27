use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::catch_unwind;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::NIN_SELECT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, LoadIconW, MSG,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, TranslateMessage, UnregisterClassW,
    WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_ENDSESSION, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Error, PCWSTR, Result, w};

pub(super) const TRAY: u32 = WM_APP + 1;
// MAKEINTRESOURCEW(1) encodes the resource ID, never a string pointer.
pub(super) const ICON: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
const CLASS: PCWSTR = w!("WinPrompt.Host");
const KEY_SELECT: u32 = NIN_SELECT | 1;

pub(super) enum Event {
    TaskbarCreated,
    Menu(POINT),
    Exit,
}

thread_local! {
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static TASKBAR: u32 = register_taskbar();
}

fn register_taskbar() -> u32 {
    // SAFETY: RegisterWindowMessageW copies this static, terminated string.
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

pub(super) struct Host {
    pub(super) hwnd: HWND,
    instance: HINSTANCE,
}

impl Host {
    pub(super) fn new() -> Result<Self> {
        if TASKBAR.with(|value| *value) == 0 {
            return Err(Error::from_thread());
        }

        // SAFETY: The class and procedure live for the process. Both registration
        // and destruction occur on this thread. The class uses a shared icon.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(callback),
                hInstance: instance,
                hIcon: LoadIconW(Some(instance), ICON)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(Error::from_thread());
            }

            // A hidden top-level window receives shell broadcasts.
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                w!("WinPrompt host"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            );
            match hwnd {
                Ok(hwnd) => Ok(Self { hwnd, instance }),
                Err(error) => {
                    let _ = UnregisterClassW(CLASS, Some(instance));
                    Err(error)
                }
            }
        }
    }

    pub(super) fn next(&self) -> std::result::Result<Event, &'static str> {
        loop {
            if let Some(event) = EVENTS.with_borrow_mut(VecDeque::pop_front) {
                return Ok(event);
            }

            let mut message = MSG::default();
            // SAFETY: This UI thread dispatches its own initialized, unfiltered
            // message. No borrow of the event queue spans a reentrant callback.
            unsafe {
                match GetMessageW(&mut message, None, 0, 0).0 {
                    -1 => return Err("Windows could not deliver messages."),
                    0 if message.wParam.0 != 0 => return Err("WinPrompt stopped unexpectedly."),
                    0 => return Ok(Event::Exit),
                    _ => {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: These resources were acquired by this thread, in reverse order.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

extern "system" fn callback(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    catch_unwind(|| {
        let event = match msg {
            WM_CLOSE => Event::Exit,
            WM_ENDSESSION if wp.0 != 0 => Event::Exit,
            TRAY => match (lp.0 & 0xffff) as u32 {
                NIN_SELECT | KEY_SELECT | WM_CONTEXTMENU => Event::Menu(POINT {
                    x: wp.0 as i16 as i32,
                    y: (wp.0 >> 16) as i16 as i32,
                }),
                _ => return LRESULT(0),
            },
            _ if TASKBAR.with(|value| msg == *value) => Event::TaskbarCreated,
            _ => {
                // SAFETY: Forward unmodified parameters synchronously to Windows.
                return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            }
        };
        EVENTS.with_borrow_mut(|events| events.push_back(event));
        LRESULT(0)
    })
    .unwrap_or_else(|_| {
        // SAFETY: Ask only the current UI message pump to fail closed.
        unsafe { PostQuitMessage(1) };
        LRESULT(0)
    })
}

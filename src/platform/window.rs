mod gestures;
mod input;
mod review;
mod timer;
mod tooltip;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::panic::catch_unwind;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, SetFocus,
};
use windows::Win32::UI::Shell::NIN_SELECT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EndMenu, HWND_NOTOPMOST,
    HWND_TOPMOST, IDC_ARROW, IsIconic, LoadCursorW, LoadIconW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    PBT_POWERSETTINGCHANGE, PM_REMOVE, PeekMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassW,
    RegisterWindowMessageW, SW_HIDE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW, WM_APP,
    WM_CLOSE, WM_CONTEXTMENU, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_GESTURE,
    WM_GETOBJECT, WM_POWERBROADCAST, WM_QUIT, WM_SETTINGCHANGE, WM_THEMECHANGED, WM_TIMECHANGE,
    WM_WTSSESSION_CHANGE, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Error, PCWSTR, Result, w};

use super::accessibility::{Accessibility, Ticket};
use super::session::Change;
use super::signal::{Signal, millis};

pub(super) const TRAY: u32 = WM_APP + 1;
pub(crate) const DESKTOP: u32 = WM_APP + 2;
const AUTOMATION: u32 = WM_APP + 3;
pub(crate) const MATERIAL: u32 = WM_APP + 4;
// MAKEINTRESOURCEW(1) encodes the resource ID, never a string pointer.
pub(super) const ICON: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
const CLASS: PCWSTR = w!("WinPrompt.Host");
const WIDGET: PCWSTR = w!("WinPrompt.Widget");
// The SDK defines NIN_KEYSELECT as a macro, absent from the generated bindings.
pub(crate) const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

pub(crate) enum Event {
    Wake,
    TaskbarCreated,
    Menu(POINT),
    Review(usize, bool),
    TrayOpen { keyboard: bool },
    Exit,
    Desktop,
    Display,
    Repaint,
    Clock,
    Session(Change),
    Suspend(bool),
    Pointer(Pointer, POINT),
    Wheel(i16),
    Pan(i32),
    Leave,
    Cancel,
    Key(Key),
    Automation(Ticket),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pointer {
    Down,
    Move { left_down: bool },
    Hover,
    Up,
}

pub(crate) enum Key {
    Tab(bool),
    Arrow(bool),
    Invoke,
    Page(bool),
    Edge(bool),
    Escape,
}

thread_local! {
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static TASKBAR: u32 = register_taskbar();
    static ACCESS: RefCell<Option<Accessibility>> = const { RefCell::new(None) };
    static INTERACTIVE: Cell<bool> = const { Cell::new(false) };
}

fn register_taskbar() -> u32 {
    // SAFETY: RegisterWindowMessageW copies this static, terminated string.
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

struct Window {
    hwnd: HWND,
    instance: HINSTANCE,
    class: PCWSTR,
}

impl Window {
    fn new(widget: bool) -> Result<Self> {
        let (name, title, extra) = if widget {
            (WIDGET, w!("WinPrompt"), WS_EX_NOREDIRECTIONBITMAP)
        } else {
            (CLASS, w!("WinPrompt host"), Default::default())
        };

        // SAFETY: Class names and callbacks live for the process. The class uses
        // shared icons and cursors. Window owns the registration and HWND on this STA.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(if widget { widget_callback } else { callback }),
                hInstance: instance,
                hIcon: LoadIconW(Some(instance), ICON)?,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(Error::from_thread());
            }

            // The hidden top-level window receives shell broadcasts.
            match CreateWindowExW(
                WS_EX_TOOLWINDOW | extra,
                name,
                title,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            ) {
                Ok(hwnd) => Ok(Self {
                    hwnd,
                    instance,
                    class: name,
                }),
                Err(error) => {
                    let _ = UnregisterClassW(name, Some(instance));
                    Err(error)
                }
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: These resources were acquired by this thread, in reverse order.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = UnregisterClassW(self.class, Some(self.instance));
        }
    }
}

pub(crate) struct Host {
    review: Option<review::Dialog>,
    tooltip: Option<tooltip::Tooltip>,
    widget: Window,
    host: Window,
    pub(crate) access: Accessibility,
    placement: Option<(RECT, i32, bool)>,
    scrolling: Option<bool>,
    timer: timer::FrameTimer,
}

impl Host {
    pub(crate) fn new() -> Result<Self> {
        if TASKBAR.with(|value| *value) == 0 {
            return Err(Error::from_thread());
        }

        let host = Window::new(false)?;
        let widget = Window::new(true)?;
        // SAFETY: The host receives session changes until it unregisters in Drop.
        unsafe { WTSRegisterSessionNotification(host.hwnd, NOTIFY_FOR_THIS_SESSION)? };
        let access = Accessibility::new(widget.hwnd, AUTOMATION);
        ACCESS.set(Some(access.clone()));
        Ok(Self {
            review: None,
            tooltip: None,
            widget,
            host,
            access,
            placement: None,
            scrolling: None,
            timer: timer::FrameTimer::default(),
        })
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.host.hwnd
    }

    pub(crate) fn widget(&self) -> HWND {
        self.widget.hwnd
    }

    pub(crate) fn scrolling(&mut self, enabled: bool) {
        if self.scrolling != Some(enabled) {
            gestures::configure(self.widget(), enabled);
            self.scrolling = Some(enabled);
        }
    }

    pub(crate) fn hide(&mut self) {
        self.dismiss_tooltip();
        if self.placement.take().is_some() {
            self.capture(false);
            INTERACTIVE.set(false);
            // SAFETY: We own this HWND and hide without activating another window.
            unsafe {
                let _ = ShowWindow(self.widget(), SW_HIDE);
            }
            self.access.update(Default::default());
        }
    }

    pub(crate) fn place(
        &mut self,
        bounds: RECT,
        radius: i32,
        topmost: bool,
        interactive: bool,
        activate: bool,
    ) -> Result<()> {
        INTERACTIVE.set(interactive);
        let hwnd = self.widget();
        let size = |b: RECT| (b.right - b.left, b.bottom - b.top);
        let (width, height) = size(bounds);
        let changed = self.placement != Some((bounds, radius, topmost));
        let shape_changed = self
            .placement
            .is_none_or(|(b, r, _)| size(b) != size(bounds) || r != radius);
        let stack_changed = self.placement.is_none_or(|(_, _, last)| last != topmost);

        // SAFETY: All changes address the live widget on its owning STA. Windows
        // takes ownership of a successful window region. On failure it is still ours.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                if !activate {
                    return Ok(());
                }
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            if shape_changed {
                let region =
                    CreateRoundRectRgn(0, 0, width + 1, height + 1, 2 * radius, 2 * radius);
                if region.is_invalid() {
                    return Err(Error::from_thread());
                }
                if SetWindowRgn(hwnd, Some(region), false) == 0 {
                    let error = Error::from_thread();
                    let _ = DeleteObject(region.into());
                    return Err(error);
                }
            }

            if changed || activate {
                let z = if topmost {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                };
                let mut flags = SWP_SHOWWINDOW | SWP_NOACTIVATE;
                if !stack_changed {
                    flags |= SWP_NOZORDER;
                }
                SetWindowPos(hwnd, Some(z), bounds.left, bounds.top, width, height, flags)?;
                self.placement = Some((bounds, radius, topmost));
            }
            if activate && interactive && SetForegroundWindow(hwnd).as_bool() {
                let _ = SetFocus(Some(hwnd));
            }
        }
        Ok(())
    }

    pub(crate) fn capture(&self, enable: bool) {
        // SAFETY: Mouse capture is taken for this STA's widget, never released
        // on behalf of some other window or a modal menu.
        unsafe {
            if enable {
                SetCapture(self.widget());
            } else if GetCapture() == self.widget() {
                let _ = ReleaseCapture();
            }
        }
    }

    pub(crate) fn next(
        &self,
        signal: Option<&Signal>,
        timeout: Option<Duration>,
        frame: Option<Duration>,
    ) -> std::result::Result<Event, &'static str> {
        let mut message = MSG::default();
        let start = Instant::now();
        let timer = frame.and_then(|delay| self.timer.arm(delay));
        // Keep ordinary deadlines on the message wait. It also covers a
        // frame already due or a system that cannot arm a precise timer.
        let timeout = if timer.is_some() {
            timeout
        } else {
            timeout.into_iter().chain(frame).min()
        };
        let mut handles = [HANDLE::default(); 2];
        let mut count = 0;
        if let Some(worker) = signal {
            handles[count] = worker.raw();
            count += 1;
        }
        if let Some(timer) = &timer {
            handles[count] = timer.raw();
            count += 1;
        }
        let mut dispatched = 0;
        loop {
            if let Some(event) = EVENTS.with_borrow_mut(VecDeque::pop_front) {
                return Ok(event);
            }
            if dispatched >= 32 {
                return Ok(Event::Wake);
            }

            // SAFETY: This UI thread dispatches its own initialized, unfiltered
            // messages. No borrow of the event queue spans a reentrant callback.
            unsafe {
                if PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    if message.message == WM_QUIT {
                        return if message.wParam.0 == 0 {
                            Ok(Event::Exit)
                        } else {
                            Err("WinPrompt stopped unexpectedly.")
                        };
                    }
                    if !self.review.as_ref().is_some_and(|d| d.translate(&message)) {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                    dispatched += 1;
                } else if EVENTS.with_borrow(VecDeque::is_empty) {
                    use windows::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};

                    // Both handle owners live through this wait. Recalculate the
                    // relative deadline after dispatching unrelated messages.
                    let result = MsgWaitForMultipleObjectsEx(
                        Some(&handles[..count]),
                        millis(timeout.map(|limit| limit.saturating_sub(start.elapsed()))),
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                    if result == WAIT_FAILED {
                        return Err("Windows could not deliver messages.");
                    }
                    if result == WAIT_TIMEOUT || result.0 < WAIT_OBJECT_0.0 + count as u32 {
                        return Ok(Event::Wake);
                    }
                }
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        ACCESS.set(None);
        self.access.disconnect();
        // SAFETY: The registered host is still alive until after this destructor.
        unsafe {
            let _ = WTSUnRegisterSessionNotification(self.hwnd());
        }
    }
}

fn post(event: Event) -> LRESULT {
    EVENTS.with_borrow_mut(|events| {
        // A pressed move can cross the drag threshold and return before the
        // pump runs. Only passive movement is replaceable.
        if matches!(event, Event::Pointer(Pointer::Move { left_down: false }, _))
            && matches!(
                events.back(),
                Some(Event::Pointer(Pointer::Move { left_down: false }, _))
            )
        {
            events.pop_back();
        }
        events.push_back(event);
    });
    LRESULT(0)
}

fn fail(_: Box<dyn std::any::Any + Send>) -> LRESULT {
    // SAFETY: Ask only the current UI message pump to fail closed.
    unsafe { PostQuitMessage(1) };
    LRESULT(0)
}

extern "system" fn callback(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    catch_unwind(|| {
        let event = match msg {
            WM_CLOSE => Event::Exit,
            WM_ENDSESSION if wp.0 != 0 => Event::Exit,
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED => Event::Display,
            WM_TIMECHANGE => Event::Clock,
            WM_WTSSESSION_CHANGE => match Change::from_message(wp.0 as u32) {
                Some(change) => Event::Session(change),
                None => return LRESULT(0),
            },
            WM_POWERBROADCAST => match wp.0 as u32 {
                PBT_APMSUSPEND => Event::Suspend(true),
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => Event::Suspend(false),
                _ => return LRESULT(1),
            },
            TRAY => match (lp.0 & 0xffff) as u32 {
                NIN_SELECT => Event::TrayOpen { keyboard: false },
                NIN_KEYSELECT => Event::TrayOpen { keyboard: true },
                WM_CONTEXTMENU => Event::Menu(input::unpack(wp.0)),
                _ => return LRESULT(0),
            },
            DESKTOP => Event::Desktop,
            _ if TASKBAR.with(|value| msg == *value) => Event::TaskbarCreated,
            _ => {
                // SAFETY: Forward unmodified parameters synchronously to Windows.
                return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            }
        };
        if matches!(event, Event::Session(change) if change.interrupts())
            || matches!(event, Event::Suspend(true))
        {
            // SAFETY: Only dismiss this thread's active modal menu, if any.
            let _ = unsafe { EndMenu() };
        }
        post(event)
    })
    .unwrap_or_else(fail)
}

extern "system" fn widget_callback(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    catch_unwind(|| {
        match msg {
            WM_CLOSE => return post(Event::Exit),
            WM_DPICHANGED => return post(Event::Display),
            MATERIAL => return post(Event::Repaint),
            WM_POWERBROADCAST if wp.0 as u32 == PBT_POWERSETTINGCHANGE => {
                post(Event::Repaint);
                return LRESULT(1);
            }
            WM_GESTURE => {
                if let Some(result) = gestures::pan(hwnd, lp) {
                    return result;
                }
            }
            WM_GETOBJECT | AUTOMATION => {
                if let Some(access) = ACCESS.with_borrow(Clone::clone) {
                    if msg == WM_GETOBJECT {
                        if let Some(result) = access.get_object(wp, lp) {
                            return result;
                        }
                    } else if let Some(ticket) = access.ticket(wp, lp) {
                        return post(Event::Automation(ticket));
                    }
                }
            }
            _ => {
                if let Some(result) = input::translate(hwnd, msg, wp, lp) {
                    return result;
                }
            }
        }
        // SAFETY: Forward unmodified parameters synchronously to Windows.
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    })
    .unwrap_or_else(fail)
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT,
        WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    };

    use super::*;
    use crate::platform::session::Session;

    #[test]
    fn tray_activation_preserves_the_input_source() {
        // Version 4 places the icon ID in the high word of lParam.
        for (code, keyboard) in [(NIN_SELECT, false), (NIN_SELECT | 1, true)] {
            callback(
                HWND::default(),
                TRAY,
                WPARAM(0),
                LPARAM(((1 << 16) | code) as isize),
            );
            let Some(Event::TrayOpen { keyboard: actual }) =
                EVENTS.with_borrow_mut(VecDeque::pop_front)
            else {
                panic!("missing tray activation");
            };
            assert_eq!(actual, keyboard);
        }
    }

    #[test]
    fn reconnect_must_not_clear_a_lock() {
        let mut session = Session::default();
        for (code, blocked) in [
            (WTS_SESSION_LOCK, true),
            (WTS_CONSOLE_DISCONNECT, true),
            (WTS_REMOTE_CONNECT, true),
            (WTS_SESSION_UNLOCK, false),
            (WTS_REMOTE_DISCONNECT, true),
            (WTS_SESSION_LOCK, true),
            (WTS_SESSION_UNLOCK, true),
            (WTS_CONSOLE_CONNECT, false),
        ] {
            callback(
                HWND::default(),
                WM_WTSSESSION_CHANGE,
                WPARAM(code as usize),
                LPARAM(0),
            );
            let Some(Event::Session(change)) = EVENTS.with_borrow_mut(VecDeque::pop_front) else {
                panic!("missing session change");
            };
            session.change(change);
            assert_eq!(session.blocked(), blocked);
        }
    }
}

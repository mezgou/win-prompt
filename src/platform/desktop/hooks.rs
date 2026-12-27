use std::cell::RefCell;
use std::panic::catch_unwind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use windows::Win32::Foundation::{E_INVALIDARG, E_UNEXPECTED, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, OBJID_WINDOW, PostMessageW,
    WINEVENT_OUTOFCONTEXT, WM_APP, WM_CLOSE,
};
use windows_core::{Error, Result};

use super::Window;

thread_local! {
    static ROUTE: RefCell<Option<Route>> = const { RefCell::new(None) };
}

struct Route {
    signal: Arc<Signal>,
    foreground: HWINEVENTHOOK,
    location: Option<(HWINEVENTHOOK, HWND)>,
}

pub(super) struct Hooks {
    signal: Arc<Signal>,
    _foreground: Hook,
    location: Option<(Hook, Window)>,
}

impl Hooks {
    pub(super) fn new(host: HWND, message: u32) -> Result<Self> {
        // SAFETY: This reads the calling thread ID to validate the hook destination.
        let thread = unsafe { GetCurrentThreadId() };
        if !(WM_APP..0xc000).contains(&message)
            || !Window::identify(host).is_some_and(|window| window.thread == thread)
        {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if ROUTE.with_borrow(Option::is_some) {
            return Err(Error::from_hresult(E_UNEXPECTED));
        }

        let foreground = Hook::install(EVENT_SYSTEM_FOREGROUND, 0, 0)?;
        let signal = Arc::new(Signal {
            host: host.0 as isize,
            message,
            active: AtomicBool::new(true),
            pending: AtomicBool::new(false),
        });
        ROUTE.set(Some(Route {
            signal: signal.clone(),
            foreground: foreground.0,
            location: None,
        }));

        Ok(Self {
            signal,
            _foreground: foreground,
            location: None,
        })
    }

    pub(super) fn signal(&self) -> Weak<Signal> {
        Arc::downgrade(&self.signal)
    }

    pub(super) fn acknowledge(&self) {
        self.signal.pending.store(false, Ordering::Release);
    }

    pub(super) fn track(&mut self, target: Option<Window>) {
        if self.location.as_ref().map(|(_, window)| *window) == target {
            return;
        }

        // Limit the subscription to the foreground thread, then filter its child windows
        // in the callback. A disappearing window leaves foreground monitoring intact.
        let next = target.and_then(|window| {
            let hook =
                Hook::install(EVENT_OBJECT_LOCATIONCHANGE, window.process, window.thread).ok()?;
            Some((hook, window))
        });
        ROUTE.with_borrow_mut(|route| {
            if let Some(route) = route {
                route.location = next.as_ref().map(|(hook, window)| (hook.0, window.hwnd()));
            }
        });
        self.location = next;
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        self.signal.active.store(false, Ordering::Release);
        let _ = ROUTE.try_with(|route| route.replace(None));
    }
}

struct Hook(HWINEVENTHOOK);

impl Hook {
    fn install(event: u32, process: u32, thread: u32) -> Result<Self> {
        // SAFETY: Out-of-context delivery runs this process-lifetime callback on the
        // installing thread. The observer retains each hook until replacement or drop.
        let hook = unsafe {
            SetWinEventHook(
                event,
                event,
                None,
                Some(on_event),
                process,
                thread,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_invalid() {
            return Err(Error::from_thread());
        }

        Ok(Self(hook))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: Only a successfully installed hook is wrapped. This non-Send owner
        // unregisters the handle once on its installing thread.
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

pub(super) struct Signal {
    host: isize,
    message: u32,
    active: AtomicBool,
    pending: AtomicBool,
}

impl Signal {
    pub(super) fn notify(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) && !self.send(self.message) {
            self.pending.store(false, Ordering::Release);
        }
    }

    fn send(&self, message: u32) -> bool {
        if !self.active.load(Ordering::Acquire) {
            return false;
        }

        // SAFETY: The host receives only a payload-free wake or close request. This
        // asynchronous call accepts a cross-thread HWND and fails on a destroyed host.
        unsafe {
            PostMessageW(
                Some(HWND(self.host as *mut _)),
                message,
                WPARAM(0),
                LPARAM(0),
            )
        }
        .is_ok()
    }
}

unsafe extern "system" fn on_event(
    hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return;
    }

    let delivered = catch_unwind(|| {
        let signal = ROUTE.try_with(|route| {
            let binding = route.try_borrow().ok()?;
            let route = binding.as_ref()?;
            let relevant = match event {
                EVENT_SYSTEM_FOREGROUND => route.foreground == hook,
                EVENT_OBJECT_LOCATIONCHANGE => route.location == Some((hook, hwnd)),
                _ => false,
            };
            relevant.then(|| route.signal.clone())
        });

        if let Ok(Some(signal)) = signal {
            signal.notify();
        }
    });

    if delivered.is_err() {
        let signal =
            ROUTE.try_with(|route| Some(route.try_borrow().ok()?.as_ref()?.signal.clone()));
        if let Ok(Some(signal)) = signal {
            signal.send(WM_CLOSE);
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        EVENT_OBJECT_LOCATIONCHANGE, MSG, OBJID_CLIENT, OBJID_WINDOW, PM_REMOVE, PeekMessageW,
        WM_APP,
    };

    use super::{Hooks, ROUTE, Window, on_event};
    use crate::platform::desktop::tests::hidden_window;

    const WAKE: u32 = WM_APP + 222;

    fn received(host: HWND) -> bool {
        let mut message = MSG::default();
        // SAFETY: Inspect only the test host's wake message on its owning thread.
        unsafe { PeekMessageW(&mut message, Some(host), WAKE, WAKE, PM_REMOVE) }.as_bool()
    }

    #[test]
    fn one_payload_free_wake_per_burst_and_no_callbacks_after_detachment() {
        let host = hidden_window();
        let target = hidden_window();
        let mut hooks = Hooks::new(*host, WAKE).unwrap();
        assert!(Hooks::new(*host, WAKE).is_err());
        // Only the simulated location callback is under test. Foreground changes
        // in unrelated running applications must not inject extra wake messages.
        ROUTE.with_borrow_mut(|route| route.as_mut().unwrap().foreground = Default::default());
        hooks.track(Window::identify(*target));
        let handle = hooks.location.as_ref().unwrap().0.0;

        let notify = |window, object, child| {
            // SAFETY: Exercise the registered callback using fabricated event arguments.
            // No HWND is activated. An obsolete hook is only compared by identity.
            unsafe {
                on_event(
                    handle,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    window,
                    object,
                    child,
                    0,
                    0,
                )
            };
        };
        notify(*target, OBJID_CLIENT.0, 0);
        notify(*target, OBJID_WINDOW.0, 1);
        notify(*host, OBJID_WINDOW.0, 0);
        assert!(!received(*host));

        for _ in 0..100 {
            notify(*target, OBJID_WINDOW.0, 0);
        }
        assert!(received(*host));
        assert!(!received(*host));

        hooks.acknowledge();
        notify(*target, OBJID_WINDOW.0, 0);
        assert!(received(*host));

        hooks.acknowledge();
        hooks.track(None);
        notify(*target, OBJID_WINDOW.0, 0);
        assert!(!received(*host));
        drop(hooks);
        assert!(Hooks::new(*host, WAKE).is_ok());
    }
}

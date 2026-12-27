//! Desktop icons may be hosted under a different top-level window than GetShellWindow.
//! Resolve the actual shell view once per Explorer lifetime, entirely off the input path.

use std::mem::DropGuard;
use std::panic::catch_unwind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex, Weak};
use std::thread;

use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCancelCall,
    CoCreateInstance, CoDisableCallCancellation, CoEnableCallCancellation, CoInitializeEx,
    CoUninitialize, IServiceProvider,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    CSIDL_DESKTOP, IShellBrowser, IShellWindows, SID_STopLevelBrowser, SWC_DESKTOP,
    SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetShellWindow};
use windows_core::Interface;

use super::Window;
use super::hooks::Signal;

pub(super) struct Explorer {
    signal: Weak<Signal>,
    shell: Option<Window>,
    desktop: Option<DesktopView>,
    lookup: Option<Lookup>,
    dirty: bool,
}

impl Explorer {
    pub(super) fn new(signal: Weak<Signal>) -> Self {
        let mut explorer = Self {
            signal,
            shell: None,
            desktop: None,
            lookup: None,
            dirty: true,
        };
        explorer.reconcile();

        explorer
    }

    pub(super) fn invalidate(&mut self) {
        self.desktop = None;
        self.dirty = true;
        if let Some(lookup) = &self.lookup {
            lookup.cancel();
        }
    }

    pub(super) fn reconcile(&mut self) {
        // SAFETY: GetShellWindow returns a borrowed HWND or null during shell recovery.
        let shell = Window::identify(unsafe { GetShellWindow() });
        if self.shell != shell {
            self.invalidate();
            self.shell = shell;
        }

        if let Some(lookup) = &self.lookup {
            match lookup.result.try_recv() {
                Ok(view) if !lookup.cancelled() => self.desktop = view,
                Err(TryRecvError::Empty) => return,
                _ => {}
            }
            self.lookup = None;
        }

        if self.dirty
            && let Some(shell) = shell
        {
            self.dirty = false;
            self.lookup = Lookup::start(shell, self.signal.clone());
        }
    }

    pub(super) fn matches(&mut self, foreground: Window) -> bool {
        if self.shell == Some(foreground) {
            return true;
        }
        let Some(desktop) = self.desktop else {
            return false;
        };

        // Explorer folders and the taskbar can share the same process. Only this
        // specific, still-parented desktop view establishes a second positive match.
        if desktop.root.process != foreground.process {
            return false;
        }
        if !desktop.valid() {
            self.invalidate();
            self.reconcile();
            return false;
        }

        desktop.root == foreground
    }
}

#[derive(Clone, Copy)]
struct DesktopView {
    view: Window,
    root: Window,
}

impl DesktopView {
    fn valid(self) -> bool {
        if Window::identify(self.view.hwnd()) != Some(self.view) {
            return false;
        }

        // SAFETY: Query parentage for a borrowed shell HWND. A vanished window
        // produces an invalid handle rather than an owned resource.
        let ancestor = unsafe { GetAncestor(self.view.hwnd(), GA_ROOT) };
        Window::identify(ancestor) == Some(self.root)
    }
}

struct Lookup {
    result: Receiver<Option<DesktopView>>,
    call: Arc<Call>,
}

impl Lookup {
    fn start(shell: Window, signal: Weak<Signal>) -> Option<Self> {
        let (sender, result) = sync_channel(1);
        let call = Arc::new(Call::default());
        let worker = call.clone();

        // At most one temporary helper. The host never joins a live COM operation.
        thread::Builder::new()
            .name("desktop-view".into())
            .spawn(move || {
                let view = catch_unwind(|| worker.resolve(shell)).ok().flatten();
                if sender.send(view).is_ok()
                    && let Some(signal) = signal.upgrade()
                {
                    signal.notify();
                }
            })
            .ok()?;

        Some(Self { result, call })
    }

    fn cancelled(&self) -> bool {
        self.call.cancelled.load(Ordering::Acquire)
    }

    fn cancel(&self) {
        self.call.cancelled.store(true, Ordering::Release);
        if let Ok(owner) = self.call.thread.try_lock()
            && let Some(thread) = *owner
        {
            // SAFETY: Only our live, cancellable resolver publishes its ID. Holding
            // this short lifetime guard prevents reuse while requesting a zero-wait cancel.
            let _ = unsafe { CoCancelCall(thread, 0) };
        }
    }
}

impl Drop for Lookup {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default)]
struct Call {
    thread: Mutex<Option<u32>>,
    cancelled: AtomicBool,
}

impl Call {
    fn resolve(&self, shell: Window) -> Option<DesktopView> {
        // SAFETY: A new helper thread enters one STA and owns every interface until
        // the guard balances its successful initialization on this same thread.
        let initialized =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if initialized.is_err() {
            return None;
        }
        let _apartment = DropGuard::new((), |_| {
            // SAFETY: The shell interfaces and cancellation guard have already dropped.
            unsafe { CoUninitialize() };
        });

        // SAFETY: This thread is COM-initialized. Only publish its ID after cancellation
        // is enabled, and clear the ID before balancing that call.
        let enabled = unsafe { CoEnableCallCancellation(None) }.is_ok();
        let _cancellation = DropGuard::new(enabled, |enabled| {
            if enabled {
                if let Ok(mut owner) = self.thread.lock() {
                    *owner = None;
                }
                // SAFETY: This thread successfully enabled cancellation above.
                let _ = unsafe { CoDisableCallCancellation(None) };
            }
        });
        if enabled {
            // SAFETY: The ID is published only until the cancellation guard drops.
            *self.thread.lock().ok()? = Some(unsafe { GetCurrentThreadId() });
        }
        if self.cancelled.load(Ordering::Acquire) {
            return None;
        }

        desktop_view(shell)
    }
}

fn desktop_view(shell: Window) -> Option<DesktopView> {
    let location = VARIANT::from(CSIDL_DESKTOP as i32);
    let reserved = VARIANT::default();
    let mut ignored = 0;

    // SAFETY: All COM references are created, used and released on the resolver STA.
    // The local variants and required HWND output live through FindWindowSW. Only
    // validated, non-owning window identities leave this helper.
    let (view, root) = unsafe {
        let windows: IShellWindows =
            CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
        let desktop = windows
            .FindWindowSW(
                &location,
                &reserved,
                SWC_DESKTOP,
                &mut ignored,
                SWFO_NEEDDISPATCH,
            )
            .ok()?;
        let services: IServiceProvider = desktop.cast().ok()?;
        let browser: IShellBrowser = services.QueryService(&SID_STopLevelBrowser).ok()?;
        let view = browser.QueryActiveShellView().ok()?.GetWindow().ok()?;
        (view, GetAncestor(view, GA_ROOT))
    };

    let view = Window::identify(view)?;
    let root = Window::identify(root)?;
    (view.process == shell.process && root.process == shell.process)
        .then_some(DesktopView { view, root })
}

#[cfg(test)]
mod tests {
    use std::sync::Weak;

    use super::{DesktopView, Explorer, Window};
    use crate::platform::desktop::tests::hidden_window;

    #[test]
    fn only_shell_or_validated_view_roots_count_as_desktop() {
        let shell = hidden_window();
        let root = hidden_window();
        let folder = hidden_window();
        let shell = Window::identify(*shell).unwrap();
        let view = Window::identify(*root).unwrap();
        let folder = Window::identify(*folder).unwrap();
        let mut explorer = Explorer {
            signal: Weak::new(),
            shell: Some(shell),
            desktop: Some(DesktopView { view, root: view }),
            lookup: None,
            dirty: false,
        };

        assert!(explorer.matches(shell));
        assert!(explorer.matches(view));
        assert_eq!(view.process, folder.process);
        assert!(!explorer.matches(folder));

        explorer.invalidate();
        assert!(!explorer.matches(view));
        assert!(explorer.matches(shell));
        drop(root);
        assert!(!DesktopView { view, root: view }.valid());
    }
}

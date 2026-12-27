//! A UIA fragment backed by immutable, screen-coordinate descriptions of the visible widget.
//! COM calls can arrive on other threads. Providers never borrow UI state or call the reducer.

mod abi;
mod events;
mod provider;

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Accessibility::{
    UIA_E_ELEMENTNOTAVAILABLE, UIA_E_INVALIDOPERATION, UiaReturnRawElementProvider,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
use windows_core::{ComObject, Error, HRESULT, Result};

use self::provider::{Entry, View};

/// Physical screen pixels for the current widget, with controls in semantic reading order.
/// Publish the empty default on hide. Status changes are announced, so omit countdown ticks.
#[derive(Default)]
pub(crate) struct Tree {
    pub(crate) bounds: RECT,
    /// Window corner radius in the same physical pixels as the supplied bounds.
    pub(crate) radius: i32,
    pub(crate) focus: Option<u32>,
    pub(crate) items: Vec<Item>,
    pub(crate) status: Option<String>,
}

pub(crate) struct Item {
    /// Stable and unique within this widget. Never derive from an account or a transcript.
    pub(crate) id: u32,
    pub(crate) bounds: RECT,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) role: Role,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Button,
    Radio(bool),
    Range(u8),
    Text,
}

impl Role {
    fn interactive(self) -> bool {
        matches!(self, Self::Button | Self::Radio(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Focus(u32),
    Invoke(u32),
}

/// Clones remain on the UI thread, including the one used by the window procedure.
#[derive(Clone)]
pub(crate) struct Accessibility(Rc<Owner>);

struct Owner {
    bridge: Arc<Bridge>,
}

impl Accessibility {
    /// Bind one live widget HWND and a private WM_APP message for queued actions.
    pub(crate) fn new(hwnd: HWND, message: u32) -> Self {
        let bridge = Arc::new_cyclic(|weak| Bridge {
            window: hwnd.0 as isize,
            message,
            state: Mutex::new(State {
                view: Some(Arc::new(View::empty(weak.clone()))),
                pending: VecDeque::new(),
                sequence: 0,
                failed: false,
            }),
        });

        Self(Rc::new(Owner { bridge }))
    }

    /// Call outside a synchronous window message. UIA may call back into the widget.
    pub(crate) fn update(&self, tree: Tree) {
        let bridge = &self.0.bridge;
        let Ok(previous) = bridge.view() else {
            return;
        };

        let current = Arc::new(previous.replace(tree));
        {
            let Ok(mut state) = bridge.state.lock() else {
                return;
            };
            if state.failed || state.view.is_none() {
                return;
            }

            state.view = Some(current.clone());
            state.pending.retain(|request| request.valid(&current));
        }

        events::publish(&previous, &current);
    }

    /// Forward the original WM_GETOBJECT arguments unchanged and without holding a UI borrow.
    pub(crate) fn get_object(&self, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let bridge = &self.0.bridge;
        let view = bridge.view().ok()?;
        let root = view.provider().ok()?;

        // SAFETY: The owner thread supplies the live HWND and WM_GETOBJECT parameters.
        // Our strong provider reference outlives the call. UIA retains its own reference.
        Some(unsafe { UiaReturnRawElementProvider(bridge.hwnd(), wparam, lparam, &root) })
    }

    /// Accept only a live, single-use request posted by this bridge. Dispatch it like input.
    pub(crate) fn action(&self, wparam: WPARAM, lparam: LPARAM) -> Option<Action> {
        if lparam.0 != 0 {
            return None;
        }

        self.0.bridge.take(wparam.0)
    }

    /// On the owner thread, before DestroyWindow and outside any SendMessage callback.
    pub(crate) fn disconnect(&self) {
        self.0.disconnect();
    }
}

impl Owner {
    fn disconnect(&self) {
        let old = {
            let mut state = self
                .bridge
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.pending.clear();
            state.view.take()
        };

        if let Some(view) = old {
            // Reentrant WM_GETOBJECT calls must stop exposing the root before we release it.
            events::disconnect(self.bridge.hwnd(), &view);
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.disconnect();
    }
}

struct Bridge {
    // Opaque message destination only. UI objects stay with the owner thread.
    window: isize,
    message: u32,
    state: Mutex<State>,
}

struct State {
    view: Option<Arc<View>>,
    pending: VecDeque<Request>,
    sequence: usize,
    failed: bool,
}

struct Request {
    token: usize,
    target: ComObject<provider::Child>,
    action: Action,
}

impl Request {
    fn valid(&self, view: &View) -> bool {
        view.contains(&self.target.element)
    }
}

impl Bridge {
    fn hwnd(&self) -> HWND {
        HWND(self.window as *mut _)
    }

    fn view(&self) -> Result<Arc<View>> {
        let state = self.state.lock().map_err(|_| unavailable())?;
        state
            .view
            .clone()
            .filter(|_| !state.failed)
            .ok_or_else(unavailable)
    }

    fn post(&self, entry: &Entry, action: Action) -> Result<()> {
        const MAX_REQUESTS: usize = 32;

        let token = {
            let mut state = self.state.lock().map_err(|_| unavailable())?;
            if state.failed
                || !state
                    .view
                    .as_ref()
                    .is_some_and(|view| view.contains(&entry.child.element))
            {
                return Err(unavailable());
            }
            if !entry.item.role.interactive() || state.pending.len() >= MAX_REQUESTS {
                return Err(invalid());
            }

            let token = state.sequence.checked_add(1).ok_or_else(invalid)?;
            state.sequence = token;
            state.pending.push_back(Request {
                token,
                target: entry.child.clone(),
                action,
            });
            token
        };

        // SAFETY: PostMessage accepts a cross-thread HWND. Pass only an opaque integer.
        // A late or forged message cannot fabricate a target or dereference stale UI memory.
        let result =
            unsafe { PostMessageW(Some(self.hwnd()), self.message, WPARAM(token), LPARAM(0)) };
        if result.is_err() {
            self.take(token);
        }
        result
    }

    fn take(&self, token: usize) -> Option<Action> {
        let mut state = self.state.lock().ok()?;
        let position = state
            .pending
            .iter()
            .position(|queued| queued.token == token)?;
        let request = state.pending.remove(position)?;

        request
            .valid(state.view.as_ref()?)
            .then_some(request.action)
    }

    fn fail(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.pending.clear();
        let live = !state.failed && state.view.is_some();
        state.failed = true;
        drop(state);

        if live {
            // SAFETY: The window handles its ordinary close request on the UI thread.
            // There are no pointer arguments or borrowed state in the posted message.
            let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
}

fn unavailable() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn invalid() -> Error {
    Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32))
}

#[cfg(test)]
mod tests;

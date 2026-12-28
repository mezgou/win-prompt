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
use crate::app::Page;

// Compact and hidden have no detail page. Paged lists reuse row IDs across pages.
type PageKey = Option<(Page, usize)>;

/// Physical screen pixels for the current widget, with controls in semantic reading order.
/// Publish the empty default on hide. Status changes are announced, so omit countdown ticks.
#[derive(Default)]
pub(crate) struct Tree {
    /// Distinguish logical pages even if their actions or row numbers overlap.
    pub(crate) page: PageKey,
    pub(crate) viewport: Option<Viewport>,
    pub(crate) bounds: RECT,
    /// Window corner radius in the same physical pixels as the supplied bounds.
    pub(crate) radius: i32,
    pub(crate) focus: Option<u32>,
    pub(crate) items: Vec<Item>,
    pub(crate) status: Option<String>,
}

/// Vertical scroll geometry in the same DIPs as wheel and keyboard input.
#[derive(Clone, Copy)]
pub(crate) struct Viewport {
    pub(crate) offset: f32,
    pub(crate) range: f32,
    pub(crate) height: f32,
}

pub(crate) struct Item {
    /// Destination used by keyboard reveal and ScrollItem.ScrollIntoView.
    pub(crate) reveal: f32,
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
    Section,
    Text,
}

impl Role {
    fn focusable(self) -> bool {
        matches!(self, Self::Button | Self::Radio(_) | Self::Section)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Focus(u32),
    Invoke(u32),
    ScrollBy(f32),
    ScrollTo(f32),
}

/// One posted message accepted by the window procedure. Only the UI loop
/// can resolve it against the view that is current after a modal menu returns.
pub(crate) struct Ticket(usize);

impl Action {
    pub(crate) fn scroll_delta(self, offset: f32) -> Option<f32> {
        match self {
            Self::ScrollBy(amount) => Some(amount),
            Self::ScrollTo(destination) => Some(destination - offset),
            Self::Focus(_) | Self::Invoke(_) => None,
        }
    }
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
                closing: false,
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
        // Windows asks retiring fragments for their parent and runtime ID.
        // Keep the old snapshot readable until UIA has released those references.
        events::retire(&previous, &current);
        {
            let Ok(mut state) = bridge.state.lock() else {
                return;
            };
            if state.failed || state.closing || state.view.is_none() {
                return;
            }

            state.view = Some(current.clone());
            state
                .pending
                .retain(|request| request.resolve(&current).is_some());
        }

        events::publish(&previous, &current);
    }

    /// Forward the original WM_GETOBJECT arguments unchanged and without holding a UI borrow.
    pub(crate) fn get_object(&self, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let bridge = &self.0.bridge;
        let view = {
            let state = bridge.state.lock().ok()?;
            if state.failed || state.closing {
                return None;
            }
            state.view.clone()?
        };
        let root = view.provider().ok()?;

        // SAFETY: The owner thread supplies the live HWND and WM_GETOBJECT parameters.
        // Our strong provider reference outlives the call. UIA retains its own reference.
        Some(unsafe { UiaReturnRawElementProvider(bridge.hwnd(), wparam, lparam, &root) })
    }

    /// Accept only one copy of a live request posted by this bridge.
    pub(crate) fn ticket(&self, wparam: WPARAM, lparam: LPARAM) -> Option<Ticket> {
        if lparam.0 != 0 {
            return None;
        }

        let mut state = self.0.bridge.state.lock().ok()?;
        let request = state.pending.iter_mut().find(|r| r.token == wparam.0)?;
        if request.accepted {
            return None;
        }

        request.accepted = true;
        Some(Ticket(request.token))
    }

    pub(crate) fn action(&self, ticket: Ticket) -> Option<Action> {
        self.0.bridge.take(ticket.0)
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
            if state.closing {
                return;
            }
            state.closing = true;
            state.pending.clear();
            state.view.clone()
        };

        if let Some(view) = old {
            // Block reentrant WM_GETOBJECT and actions first. Windows still
            // needs the root and runtime IDs during UiaDisconnectProvider.
            events::disconnect(self.bridge.hwnd(), &view);
            self.bridge
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .view = None;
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
    closing: bool,
    failed: bool,
}

struct Request {
    token: usize,
    accepted: bool,
    page: PageKey,
    target: Option<ComObject<provider::Child>>,
    action: Action,
}

impl Request {
    fn resolve(&self, view: &View) -> Option<Action> {
        if self.page != view.page {
            return None;
        }
        if matches!(self.action, Action::ScrollBy(_) | Action::ScrollTo(_)) {
            view.viewport?;
        }

        if let Some(target) = &self.target {
            let entry = view.entry(&target.element)?;
            // A resize or another scroll can change how far this row needs to move.
            if matches!(self.action, Action::ScrollTo(_)) {
                return Some(Action::ScrollTo(entry.item.reveal));
            }
        }
        Some(self.action)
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

    fn post(&self, view: &View, entry: Option<&Entry>, action: Action) -> Result<()> {
        const MAX_REQUESTS: usize = 32;

        let mut state = self.state.lock().map_err(|_| unavailable())?;
        let token = state.sequence.checked_add(1).ok_or_else(invalid)?;
        let request = Request {
            token,
            accepted: false,
            page: view.page,
            target: entry.map(|entry| entry.child.clone()),
            action,
        };
        let current = state.view.as_ref().ok_or_else(unavailable)?;
        if state.failed || state.closing || request.resolve(current).is_none() {
            return Err(unavailable());
        }
        if state.pending.len() >= MAX_REQUESTS {
            return Err(invalid());
        }

        // SAFETY: PostMessage only queues an opaque token. Hold the mailbox lock
        // through this asynchronous call so disconnect cannot release or recycle
        // the HWND between validation and posting. No UI or COM callback runs here.
        unsafe { PostMessageW(Some(self.hwnd()), self.message, WPARAM(token), LPARAM(0))? };
        state.sequence = token;
        state.pending.push_back(request);
        Ok(())
    }

    fn take(&self, token: usize) -> Option<Action> {
        let mut state = self.state.lock().ok()?;
        let position = state
            .pending
            .iter()
            .position(|queued| queued.token == token)?;
        let request = state.pending.remove(position)?;

        request.resolve(state.view.as_ref()?)
    }

    fn fail(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.pending.clear();
        let live = !state.failed && !state.closing && state.view.is_some();
        state.failed = true;

        if live {
            // SAFETY: The window handles its ordinary close request on the UI thread.
            // Keep teardown excluded until PostMessage has consumed the destination.
            let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
}

fn offscreen(bounds: RECT) -> bool {
    bounds.right <= bounds.left || bounds.bottom <= bounds.top
}

fn unavailable() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}

fn invalid() -> Error {
    Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32))
}

#[cfg(test)]
#[path = "../../tests/support/automation/desktop.rs"]
pub(crate) mod desktop;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::with_test_window;

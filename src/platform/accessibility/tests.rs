use std::cell::RefCell;
use std::panic::catch_unwind;
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_POINTER, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance,
    CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetUBound};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IInvokeProvider, IRangeValueProvider, IRawElementProviderFragment,
    IRawElementProviderFragmentRoot, IRawElementProviderSimple, IScrollItemProvider,
    IScrollProvider, ISelectionItemProvider, ISelectionProvider, IUIAutomation,
    IUIAutomationInvokePattern, IUIAutomationRangeValuePattern, IUIAutomationSelectionItemPattern,
    IUIAutomationSelectionPattern, NavigateDirection_FirstChild, NavigateDirection_LastChild,
    NavigateDirection_NextSibling, NavigateDirection_Parent, NavigateDirection_PreviousSibling,
    ScrollAmount_LargeIncrement, ScrollAmount_NoAmount, UIA_ButtonControlTypeId,
    UIA_InvokePatternId, UIA_ProgressBarControlTypeId, UIA_RadioButtonControlTypeId,
    UIA_RangeValuePatternId, UIA_ScrollItemPatternId, UIA_ScrollPatternId,
    UIA_ScrollPatternNoScroll, UIA_SelectionItemPatternId, UIA_SelectionPatternId,
    UIA_TextControlTypeId, UiaAppendRuntimeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassW, WM_APP,
    WM_GETOBJECT, WNDCLASSW, WS_EX_NOACTIVATE, WS_POPUP,
};
use windows_core::{Interface, Result, w};

use super::{Accessibility, Action, Item, Role, Tree, Viewport, desktop, unavailable};
use crate::app::Page;

impl Accessibility {
    /// Check the published value now and keep the snapshot alive to detect
    /// accidental UIA publications on later, graphics-only frames.
    pub(crate) fn assert_quota(
        &self,
        expanded: bool,
        percent: u8,
    ) -> Result<impl Fn() -> Result<()> + '_> {
        let view = self.0.bridge.view()?;
        let label = format!("5-hour limit, {percent} percent remaining.");
        if expanded {
            let entry = view
                .entries
                .iter()
                .find(|e| e.item.name.starts_with(&label))
                .unwrap();
            let provider = entry.provider()?;
            // SAFETY: The widget STA owns the live provider and retains this view.
            unsafe {
                let range: IRangeValueProvider = provider
                    .GetPatternProvider(UIA_RangeValuePatternId)?
                    .cast()?;
                assert_eq!(range.Value()?, f64::from(percent));
            }
        } else {
            let button = view.find(1).unwrap();
            assert!(button.item.description.contains(&label));
        }
        Ok(move || {
            assert!(Arc::ptr_eq(&view, &self.0.bridge.view()?));
            Ok(())
        })
    }

    /// Ask the published provider, independently of the widget's render state.
    pub(crate) fn assert_focus(&self, id: u32) -> Result<IRawElementProviderFragment> {
        let view = self.0.bridge.view()?;
        let root: IRawElementProviderFragmentRoot = view.provider()?.cast()?;
        let expected = view.find(id).expect("missing focus target").provider()?;
        // SAFETY: The widget STA owns the live provider and retains its snapshot.
        let focus = unsafe { root.GetFocus()? };
        assert_eq!(focus, expected.cast::<IRawElementProviderFragment>()?);
        Ok(focus)
    }
}

const REQUEST: u32 = WM_APP + 37;

thread_local! {
    static HANDLER: RefCell<Option<Accessibility>> = const { RefCell::new(None) };
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_GETOBJECT {
        let reply = catch_unwind(|| {
            let handler = HANDLER.with_borrow(Clone::clone)?;
            handler.get_object(wparam, lparam)
        });
        if let Ok(Some(value)) = reply {
            return value;
        }
    }

    // SAFETY: The test window is alive while Windows invokes this callback and
    // receives precisely the original message and argument values.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

struct Apartment;

impl Apartment {
    fn new(model: COINIT) -> Self {
        // SAFETY: Each fresh test thread balances successful COM setup on exit.
        unsafe { CoInitializeEx(None, model) }.ok().unwrap();
        Self
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: All test interfaces were released before this thread leaves COM.
        unsafe { CoUninitialize() };
    }
}

struct Window {
    hwnd: HWND,
    ui: Accessibility,
    _apartment: Apartment,
    _serial: MutexGuard<'static, ()>,
}

impl Window {
    fn new() -> Self {
        let window = Self::empty();
        window.ui.update(expanded(74));
        window
    }

    fn empty() -> Self {
        static CLASS: OnceLock<u16> = OnceLock::new();
        static STA: Mutex<()> = Mutex::new(());

        // The first COM STA must outlive the others. Serializing the test owners avoids
        // tearing it down under a concurrent client during ElementFromHandle.
        let serial = STA.lock().unwrap_or_else(|error| error.into_inner());

        let apartment = Apartment::new(COINIT_APARTMENTTHREADED);
        let class = w!("WinPrompt.Accessibility.Test");
        // SAFETY: The test executable and its callback live for the process lifetime.
        // The class and strings are static. The test HWND stays hidden and nonactivating.
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None).unwrap().into();
            let atom = CLASS.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    lpszClassName: class,
                    hInstance: instance,
                    ..Default::default()
                })
            });
            assert_ne!(*atom, 0);
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                class,
                w!("Synthetic widget"),
                WS_POPUP,
                10,
                10,
                376,
                400,
                None,
                None,
                Some(instance),
                None,
            )
            .unwrap()
        };
        let ui = Accessibility::new(hwnd, REQUEST);
        HANDLER.set(Some(ui.clone()));

        Self {
            hwnd,
            ui,
            _apartment: apartment,
            _serial: serial,
        }
    }

    fn root(&self) -> IRawElementProviderSimple {
        self.ui.0.bridge.view().unwrap().provider().unwrap()
    }

    fn action(&self, word: WPARAM, long: LPARAM) -> Option<Action> {
        self.ui
            .ticket(word, long)
            .and_then(|ticket| self.ui.action(ticket))
    }

    fn message(&self) -> (WPARAM, LPARAM) {
        let mut message = MSG::default();
        // SAFETY: The current thread owns the HWND and writable message storage.
        let received =
            unsafe { PeekMessageW(&mut message, Some(self.hwnd), REQUEST, REQUEST, PM_REMOVE) };
        assert!(received.as_bool());

        (message.wParam, message.lParam)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        HANDLER.set(None);
        self.ui.disconnect();
        // SAFETY: This hidden HWND was created by this thread, and its provider is detached.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

pub(crate) fn with_test_window<T>(run: impl FnOnce(HWND, &Accessibility, u32) -> T) -> T {
    let window = Window::empty();
    run(window.hwnd, &window.ui, REQUEST)
}

fn expanded(remaining: u8) -> Tree {
    let labels = [
        ("Account details · Plus", Role::Button),
        ("5-hour limit", Role::Range(remaining)),
        ("Today", Role::Radio(true)),
        ("7 days", Role::Radio(false)),
        ("This month", Role::Radio(false)),
        ("Partial history", Role::Text),
    ];
    let items = labels
        .into_iter()
        .enumerate()
        .map(|(index, (name, role))| {
            let top = 36 + index as i32 * 48;
            Item {
                id: index as u32 + 1,
                reveal: 0.0,
                bounds: RECT {
                    left: 36,
                    top,
                    right: 360,
                    bottom: top + 44,
                },
                name: name.to_owned(),
                description: String::new(),
                role,
            }
        })
        .collect();

    Tree {
        bounds: RECT {
            left: 10,
            top: 10,
            right: 386,
            bottom: 410,
        },
        radius: 36.0,
        focus: Some(1),
        items,
        ..Tree::default()
    }
}

#[test]
fn uninitialized_out_parameters_receive_null_at_fragment_edges() -> Result<()> {
    desktop::create(|_| check_fragment_boundaries(Window::new()))
}

fn check_fragment_boundaries(window: Window) -> Result<()> {
    let root = window.root();
    let fragment: IRawElementProviderFragment = root.cast()?;
    let query: IRawElementProviderFragmentRoot = root.cast()?;

    // SAFETY: The UIA interfaces and writable out slots are live. Non-null sentinels
    // stand for uninitialized COM output and are never dereferenced or released.
    unsafe {
        let mut output = ptr::dangling_mut();
        (fragment.vtable().Navigate)(fragment.as_raw(), NavigateDirection_Parent, &mut output)
            .ok()?;
        assert!(output.is_null());
        let first = fragment.Navigate(NavigateDirection_FirstChild)?;
        let last = fragment.Navigate(NavigateDirection_LastChild)?;
        assert_eq!(query.GetFocus()?, first);
        assert_eq!(query.ElementProviderFromPoint(36.0, 36.0)?, first);
        assert_eq!(first.Navigate(NavigateDirection_Parent)?, fragment);
        assert_eq!(first.FragmentRoot()?, query);
        assert!(fragment.GetRuntimeId()?.is_null());
        assert!(first.GetEmbeddedFragmentRoots()?.is_null());

        output = ptr::dangling_mut();
        (last.vtable().Navigate)(last.as_raw(), NavigateDirection_NextSibling, &mut output).ok()?;
        assert!(output.is_null());
        output = ptr::dangling_mut();
        (query.vtable().ElementProviderFromPoint)(query.as_raw(), 360.0, 36.0, &mut output).ok()?;
        assert!(output.is_null());

        let button: IRawElementProviderSimple = first.cast()?;
        output = ptr::dangling_mut();
        (button.vtable().HostRawElementProvider)(button.as_raw(), &mut output).ok()?;
        assert!(output.is_null());
        output = ptr::dangling_mut();
        (button.vtable().GetPatternProvider)(button.as_raw(), UIA_RangeValuePatternId, &mut output)
            .ok()?;
        assert!(output.is_null());
        assert_eq!(
            (button.vtable().ProviderOptions)(button.as_raw(), ptr::null_mut()),
            E_POINTER
        );
    }

    Ok(())
}

#[test]
fn range_is_read_only_and_runtime_id_stays_stable_during_refresh() -> Result<()> {
    desktop::create(|_| check_read_only_range(Window::new()))
}

fn check_read_only_range(window: Window) -> Result<()> {
    let fragment: IRawElementProviderFragment = window.root().cast()?;

    // SAFETY: Each call borrows a retained test interface. GetRuntimeId transfers a
    // two-element integer SAFEARRAY which is released immediately after copying.
    unsafe {
        let first = fragment.Navigate(NavigateDirection_FirstChild)?;
        let second = first.Navigate(NavigateDirection_NextSibling)?;
        assert_eq!(second.Navigate(NavigateDirection_PreviousSibling)?, first);
        let bounds = second.BoundingRectangle()?;
        assert_eq!(
            (bounds.left, bounds.top, bounds.width, bounds.height),
            (36.0, 84.0, 324.0, 44.0)
        );
        let id = second.GetRuntimeId()?;
        let mut values = [0_i32; 2];
        for (index, value) in values.iter_mut().enumerate() {
            SafeArrayGetElement(id, &(index as i32), ptr::from_mut(value).cast())?;
        }
        SafeArrayDestroy(id)?;
        assert_eq!(values, [UiaAppendRuntimeId as i32, 2]);

        let simple: IRawElementProviderSimple = second.cast()?;
        let range: IRangeValueProvider =
            simple.GetPatternProvider(UIA_RangeValuePatternId)?.cast()?;
        assert_eq!(
            (range.Minimum()?, range.Maximum()?, range.Value()?),
            (0.0, 100.0, 74.0)
        );
        assert!(range.IsReadOnly()?.as_bool());
        assert!(range.SetValue(100.0).is_err());
        assert!(range.SmallChange()?.is_nan());
        assert!(second.SetFocus().is_err());

        window.ui.update(expanded(0));
        assert_eq!(range.Value()?, 0.0);
        window.ui.update(expanded(100));
        assert_eq!(range.Value()?, 100.0);
    }

    Ok(())
}

#[test]
fn stale_actions_and_stale_clients_cannot_target_reused_ids() -> Result<()> {
    desktop::create(|_| check_reused_ids(Window::new()))
}

fn check_reused_ids(window: Window) -> Result<()> {
    let root: IRawElementProviderFragment = window.root().cast()?;
    // SAFETY: All calls use the live root and a reference-counted child. Later calls on
    // the detached provider must fail, even after an element with the same ID appears.
    let invoke: IInvokeProvider = unsafe {
        let button = root.Navigate(NavigateDirection_FirstChild)?;
        button.SetFocus()?;
        button
            .cast::<IRawElementProviderSimple>()?
            .GetPatternProvider(UIA_InvokePatternId)?
            .cast()?
    };
    let (word, long) = window.message();
    assert_eq!(window.action(word, LPARAM(1)), None);
    assert_eq!(window.action(word, long), Some(Action::Focus(1)));
    assert_eq!(window.action(word, long), None);

    // SAFETY: Invoke owns a strong COM reference and never borrows the UI thread.
    unsafe { invoke.Invoke()? };
    let (word, long) = window.message();
    window.ui.update(Tree::default());
    window.ui.update(expanded(74));

    assert_eq!(window.action(word, long), None);
    // SAFETY: A retained COM object remains valid after removal, but loses access to the view.
    let error = unsafe { invoke.Invoke() }.unwrap_err();
    assert_eq!(error.code(), unavailable().code());

    window.ui.disconnect();
    assert!(window.ui.get_object(WPARAM(0), LPARAM(0)).is_none());
    // SAFETY: The detached root is still strongly owned by this test.
    let error = unsafe { root.BoundingRectangle() }.unwrap_err();
    assert_eq!(error.code(), unavailable().code());
    Ok(())
}

#[test]
fn same_rows_on_another_page_invalidate_old_clients_and_pending_actions() -> Result<()> {
    desktop::create(|_| check_page_change(Window::new()))
}

fn check_page_change(window: Window) -> Result<()> {
    let mut tree = expanded(74);
    tree.page = Some((Page::Account, 3));
    tree.items[0].role = Role::Section;
    tree.viewport = Some(Viewport {
        offset: 0.0,
        range: 300.0,
        height: 140.0,
    });
    window.ui.update(tree);

    let root = window.root();
    // SAFETY: All interfaces are retained on their owner STA. The old section
    // remains a valid COM reference after being removed from the current page.
    unsafe {
        let section = root
            .cast::<IRawElementProviderFragment>()?
            .Navigate(NavigateDirection_FirstChild)?;
        let simple = section.cast::<IRawElementProviderSimple>()?;
        assert!(simple.GetPatternProvider(UIA_InvokePatternId).is_err());
        section.SetFocus()?;
        let focus = window.message();
        let accepted = window.ui.ticket(focus.0, focus.1).unwrap();
        assert!(window.ui.ticket(focus.0, focus.1).is_none());

        let scroll = root
            .GetPatternProvider(UIA_ScrollPatternId)?
            .cast::<IScrollProvider>()?;
        for bad in [f64::NAN, f64::INFINITY, -2.0, 100.1] {
            assert!(
                scroll
                    .SetScrollPercent(UIA_ScrollPatternNoScroll, bad)
                    .is_err()
            );
        }
        assert!(
            scroll
                .Scroll(ScrollAmount_LargeIncrement, ScrollAmount_NoAmount)
                .is_err()
        );
        scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement)?;
        let page = window.message();

        let mut next = expanded(74);
        next.page = Some((Page::Account, 4));
        next.items[0].role = Role::Section;
        next.viewport = Some(Viewport {
            offset: 0.0,
            range: 300.0,
            height: 140.0,
        });
        window.ui.update(next);
        assert!(window.ui.action(accepted).is_none());
        assert!(window.action(page.0, page.1).is_none());
        assert_eq!(section.SetFocus().unwrap_err().code(), unavailable().code());

        window.ui.update(Tree::default());
        assert!(!scroll.VerticallyScrollable()?.as_bool());
        assert_eq!(scroll.VerticalScrollPercent()?, UIA_ScrollPatternNoScroll);
        assert_eq!(scroll.VerticalViewSize()?, 100.0);
    }
    Ok(())
}

#[test]
fn pending_reveal_tracks_the_current_layout_until_dispatch() -> Result<()> {
    desktop::create(|_| {
        let window = Window::new();
        let clipped = |reveal| {
            let mut tree = expanded(74);
            tree.viewport = Some(Viewport {
                offset: 0.0,
                range: 300.0,
                height: 140.0,
            });
            tree.items[5].reveal = reveal;
            tree.items[5].bounds = RECT::default();
            tree
        };
        window.ui.update(clipped(90.0));

        // SAFETY: The provider stays alive for the call. The test only sends
        // requests through this hidden fixture's own bounded mailbox.
        unsafe {
            let last = window
                .root()
                .cast::<IRawElementProviderFragment>()?
                .Navigate(NavigateDirection_LastChild)?
                .cast::<IRawElementProviderSimple>()?;
            let item = last
                .GetPatternProvider(UIA_ScrollItemPatternId)?
                .cast::<IScrollItemProvider>()?;
            item.ScrollIntoView()?;
        }
        let (word, long) = window.message();
        let ticket = window.ui.ticket(word, long).unwrap();
        window.ui.update(clipped(142.0));

        assert_eq!(window.ui.action(ticket), Some(Action::ScrollTo(142.0)));
        Ok(())
    })
}

#[test]
fn paged_selector_keeps_its_group_when_the_selected_bucket_is_on_another_page() -> Result<()> {
    desktop::create(|_| check_empty_selection(Window::new()))
}

fn check_empty_selection(window: Window) -> Result<()> {
    let mut tree = expanded(74);
    tree.items[2].role = Role::Radio(false);
    window.ui.update(tree);

    // SAFETY: The provider lives on this STA. GetSelection transfers a valid
    // empty SAFEARRAY, which the caller releases after checking its bound.
    unsafe {
        let group = window
            .root()
            .GetPatternProvider(UIA_SelectionPatternId)?
            .cast::<ISelectionProvider>()?;
        assert!(!group.IsSelectionRequired()?.as_bool());
        let none = group.GetSelection()?;
        assert!(!none.is_null());
        let last = SafeArrayGetUBound(none, 1);
        SafeArrayDestroy(none)?;
        assert_eq!(last?, -1);

        let view = window.ui.0.bridge.view()?;
        let radio = |id| {
            view.find(id)
                .unwrap()
                .provider()?
                .GetPatternProvider(UIA_SelectionItemPatternId)?
                .cast::<ISelectionItemProvider>()
        };
        let first = radio(3)?;
        first.AddToSelection()?;
        let (word, long) = window.message();
        assert_eq!(window.action(word, long), Some(Action::Invoke(3)));

        window.ui.update(expanded(74));
        assert!(group.IsSelectionRequired()?.as_bool());
        assert!(first.IsSelected()?.as_bool());
        first.AddToSelection()?;
        assert!(first.RemoveFromSelection().is_err());
        assert!(radio(4)?.AddToSelection().is_err());
        radio(4)?.RemoveFromSelection()?;
        assert!(window.ui.0.bridge.state.lock().unwrap().pending.is_empty());
    }
    Ok(())
}

#[test]
fn compact_is_one_target_inside_the_rounded_physical_bounds() -> Result<()> {
    desktop::create(|_| check_compact_bounds(Window::new()))
}

fn check_compact_bounds(window: Window) -> Result<()> {
    let bounds = RECT {
        left: -500,
        top: -90,
        right: -164,
        bottom: -30,
    };
    window.ui.update(Tree {
        bounds,
        radius: 30.0,
        items: vec![Item {
            id: 21,
            reveal: 0.0,
            bounds,
            name: "Open WinPrompt".into(),
            description: "Weekly limit, 38 percent remaining".into(),
            role: Role::Button,
        }],
        ..Tree::default()
    });

    let query: IRawElementProviderFragmentRoot = window.root().cast()?;
    // SAFETY: The root is valid for this query. The sentinel represents uninitialized
    // storage and the provider must replace it with a null result outside the capsule.
    unsafe {
        let middle = query.ElementProviderFromPoint(-400.0, -60.0)?;
        assert_eq!(query.ElementProviderFromPoint(-500.0, -60.0)?, middle);
        assert_eq!(query.ElementProviderFromPoint(-478.0, -90.0)?, middle);
        assert_eq!(query.ElementProviderFromPoint(-187.0, -31.0)?, middle);
        let mut output = ptr::dangling_mut();
        (query.vtable().ElementProviderFromPoint)(query.as_raw(), -479.0, -90.0, &mut output)
            .ok()?;
        assert!(output.is_null());
        output = ptr::dangling_mut();
        (query.vtable().ElementProviderFromPoint)(query.as_raw(), -499.0, -89.0, &mut output)
            .ok()?;
        assert!(output.is_null());
    }

    Ok(())
}

#[test]
fn concurrent_calls_are_bounded_without_losing_accepted_actions() -> Result<()> {
    desktop::create(|name| check_mailbox(Window::new(), &name))
}

fn check_mailbox(window: Window, name: &str) -> Result<()> {
    let view = window.ui.0.bridge.view()?;
    let button = &view.find(1).unwrap().child;

    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(move || {
                desktop::join(name, move || {
                    let _apartment = Apartment::new(COINIT_MULTITHREADED);
                    let invoke = button.to_interface::<IInvokeProvider>();
                    for _ in 0..8 {
                        // SAFETY: This test invokes the agile provider on an initialized
                        // worker MTA. Only its synchronized bridge can access the current view.
                        unsafe { invoke.Invoke()? };
                    }
                    Ok(())
                })
                .unwrap()
            });
        }
        for remaining in 0..=20 {
            window.ui.update(expanded(remaining));
        }
    });

    let invoke = button.to_interface::<IInvokeProvider>();
    let mut tickets = Vec::new();
    for _ in 0..32 {
        let (word, long) = window.message();
        tickets.push(window.ui.ticket(word, long).unwrap());
    }

    // SAFETY: The provider is strongly held while the simulated modal loop
    // retains all accepted requests. It must not bypass the mailbox bound.
    let overflow = unsafe { invoke.Invoke() };
    assert!(overflow.is_err());
    for ticket in tickets {
        assert_eq!(window.ui.action(ticket), Some(Action::Invoke(1)));
    }
    Ok(())
}

#[test]
fn windows_client_reads_and_operates_a_hidden_synthetic_widget() -> Result<()> {
    desktop::create(|name| check_windows_client(Window::new(), name))
}

fn check_windows_client(window: Window, name: String) -> Result<()> {
    let address = window.hwnd.0 as isize;
    let client = thread::spawn(move || {
        desktop::join(&name, || {
            inspect(HWND(address as *mut _));
            Ok(())
        })
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut actions = Vec::new();
    loop {
        assert!(
            Instant::now() < deadline,
            "test UI Automation client timed out"
        );
        let done = client.is_finished();
        let mut message = MSG::default();
        // SAFETY: The synthetic HWND is owned here. Pump the current test STA while
        // Windows sends WM_GETOBJECT or dispatches COM calls from the client MTA.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.hwnd == window.hwnd && message.message == REQUEST {
                    actions.extend(window.action(message.wParam, message.lParam));
                } else {
                    DispatchMessageW(&message);
                }
            }
            if done {
                break;
            }
            MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }

    client.join().unwrap()?;
    assert_eq!(actions, [Action::Invoke(1), Action::Invoke(4)]);
    Ok(())
}

fn inspect(hwnd: HWND) {
    let _apartment = Apartment::new(COINIT_MULTITHREADED);

    // SAFETY: All UIA client objects are local to this MTA, and the test HWND remains
    // alive while the STA pumps messages. No actual user windows are inspected.
    unsafe {
        let client: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
        let root = client.ElementFromHandle(hwnd).unwrap();
        assert_eq!(root.CurrentAutomationId().unwrap(), "WinPrompt");
        let walker = client.RawViewWalker().unwrap();
        let account = walker.GetFirstChildElement(&root).unwrap();
        assert_eq!(
            account.CurrentControlType().unwrap(),
            UIA_ButtonControlTypeId
        );
        assert_eq!(account.CurrentName().unwrap(), "Account details · Plus");
        assert!(account.CurrentIsKeyboardFocusable().unwrap().as_bool());
        let invoke: IUIAutomationInvokePattern =
            account.GetCurrentPatternAs(UIA_InvokePatternId).unwrap();
        invoke.Invoke().unwrap();

        let quota = walker.GetNextSiblingElement(&account).unwrap();
        assert_eq!(
            quota.CurrentControlType().unwrap(),
            UIA_ProgressBarControlTypeId
        );
        assert!(!quota.CurrentIsKeyboardFocusable().unwrap().as_bool());
        let range: IUIAutomationRangeValuePattern =
            quota.GetCurrentPatternAs(UIA_RangeValuePatternId).unwrap();
        assert!(range.CurrentIsReadOnly().unwrap().as_bool());
        assert_eq!(range.CurrentValue().unwrap(), 74.0);

        let group: IUIAutomationSelectionPattern =
            root.GetCurrentPatternAs(UIA_SelectionPatternId).unwrap();
        let selected = group.GetCurrentSelection().unwrap();
        assert_eq!(selected.Length().unwrap(), 1);
        assert_eq!(
            selected.GetElement(0).unwrap().CurrentName().unwrap(),
            "Today"
        );

        let today = walker.GetNextSiblingElement(&quota).unwrap();
        assert_eq!(
            today.CurrentControlType().unwrap(),
            UIA_RadioButtonControlTypeId
        );
        let week = walker.GetNextSiblingElement(&today).unwrap();
        let radio: IUIAutomationSelectionItemPattern = week
            .GetCurrentPatternAs(UIA_SelectionItemPatternId)
            .unwrap();
        assert!(!radio.CurrentIsSelected().unwrap().as_bool());
        assert_eq!(
            radio
                .CurrentSelectionContainer()
                .unwrap()
                .CurrentAutomationId()
                .unwrap(),
            "WinPrompt"
        );
        radio.Select().unwrap();

        let month = walker.GetNextSiblingElement(&week).unwrap();
        let partial = walker.GetNextSiblingElement(&month).unwrap();
        assert_eq!(partial.CurrentControlType().unwrap(), UIA_TextControlTypeId);
        assert_eq!(partial.CurrentName().unwrap(), "Partial history");
    }
}

use std::cell::RefCell;
use std::panic::catch_unwind;
use std::ptr;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_POINTER, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance,
    CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IInvokeProvider, IRangeValueProvider, IRawElementProviderFragment,
    IRawElementProviderFragmentRoot, IRawElementProviderSimple, IUIAutomation,
    IUIAutomationInvokePattern, IUIAutomationRangeValuePattern, IUIAutomationSelectionItemPattern,
    IUIAutomationSelectionPattern, NavigateDirection_FirstChild, NavigateDirection_LastChild,
    NavigateDirection_NextSibling, NavigateDirection_Parent, NavigateDirection_PreviousSibling,
    UIA_ButtonControlTypeId, UIA_InvokePatternId, UIA_ProgressBarControlTypeId,
    UIA_RadioButtonControlTypeId, UIA_RangeValuePatternId, UIA_SelectionItemPatternId,
    UIA_SelectionPatternId, UIA_TextControlTypeId, UiaAppendRuntimeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassW, WM_APP,
    WM_GETOBJECT, WNDCLASSW, WS_EX_NOACTIVATE, WS_POPUP,
};
use windows_core::{Interface, Result, w};

use super::{Accessibility, Action, Item, Role, Tree, unavailable};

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
        ui.update(expanded(74));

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
        radius: 36,
        focus: Some(1),
        items,
        status: None,
    }
}

#[test]
fn uninitialized_out_parameters_receive_null_at_fragment_edges() -> Result<()> {
    let window = Window::new();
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
    let window = Window::new();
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
    let window = Window::new();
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
    assert_eq!(window.ui.action(word, LPARAM(1)), None);
    assert_eq!(window.ui.action(word, long), Some(Action::Focus(1)));
    assert_eq!(window.ui.action(word, long), None);

    // SAFETY: Invoke owns a strong COM reference and never borrows the UI thread.
    unsafe { invoke.Invoke()? };
    let (word, long) = window.message();
    window.ui.update(Tree::default());
    window.ui.update(expanded(74));

    assert_eq!(window.ui.action(word, long), None);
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
fn compact_is_one_target_inside_the_rounded_physical_bounds() -> Result<()> {
    let window = Window::new();
    let bounds = RECT {
        left: -500,
        top: -90,
        right: -164,
        bottom: -30,
    };
    window.ui.update(Tree {
        bounds,
        radius: 30,
        items: vec![Item {
            id: 21,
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
        let mut output = ptr::dangling_mut();
        (query.vtable().ElementProviderFromPoint)(query.as_raw(), -499.0, -89.0, &mut output)
            .ok()?;
        assert!(output.is_null());
    }

    Ok(())
}

#[test]
fn concurrent_calls_are_bounded_without_losing_accepted_actions() -> Result<()> {
    let window = Window::new();
    let view = window.ui.0.bridge.view()?;
    let button = &view.find(1).unwrap().child;

    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(move || {
                let _apartment = Apartment::new(COINIT_MULTITHREADED);
                let invoke = button.to_interface::<IInvokeProvider>();
                for _ in 0..8 {
                    // SAFETY: This test invokes the agile provider on an initialized
                    // worker MTA. Only its synchronized bridge can access the current view.
                    unsafe { invoke.Invoke() }.unwrap();
                }
            });
        }
        for remaining in 0..=20 {
            window.ui.update(expanded(remaining));
        }
    });

    let invoke = button.to_interface::<IInvokeProvider>();
    // SAFETY: A strong reference protects the test provider while the mailbox is full.
    let overflow = unsafe { invoke.Invoke() };
    assert!(overflow.is_err());
    for _ in 0..32 {
        let (word, long) = window.message();
        assert_eq!(window.ui.action(word, long), Some(Action::Invoke(1)));
    }
    Ok(())
}

#[test]
fn windows_client_reads_and_operates_a_hidden_synthetic_widget() -> Result<()> {
    let window = Window::new();
    let address = window.hwnd.0 as isize;
    let client = thread::spawn(move || inspect(HWND(address as *mut _)));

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
                    actions.extend(window.ui.action(message.wParam, message.lParam));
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

    client.join().unwrap();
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

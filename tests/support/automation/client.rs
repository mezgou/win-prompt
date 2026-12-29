//! This process uses only the supplied synthetic HWND. Never search the desktop,
//! query global keyboard focus or send operating-system input.

use std::mem::DropGuard;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation6, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationElement6, IUIAutomationInvokePattern, IUIAutomationRangeValuePattern,
    IUIAutomationScrollItemPattern, IUIAutomationScrollPattern, IUIAutomationSelectionItemPattern,
    IUIAutomationSelectionPattern, ScrollAmount_NoAmount, ScrollAmount_SmallIncrement,
    TreeScope_Children, UIA_ButtonControlTypeId, UIA_E_ELEMENTNOTAVAILABLE, UIA_InvokePatternId,
    UIA_ProgressBarControlTypeId, UIA_RadioButtonControlTypeId, UIA_RangeValuePatternId,
    UIA_ScrollItemPatternId, UIA_ScrollPatternId, UIA_ScrollPatternNoScroll,
    UIA_SelectionItemPatternId, UIA_SelectionPatternId, UIA_TextControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
};
use windows::core::{Interface, Result};

const SUMMARY: &[u32] = &[2, 3, 100_002, 100_003, 10, 11, 12, 4, 5];
const ACCOUNT: &[u32] = &[6, 100_001, 100_002, 100_003, 100_004, 100_005];
const USAGE: &[u32] = &[6, 100_001, 33, 34, 100_004, 100_005];
const ALLOWANCES: [&str; 2] = [
    "5-hour limit, 74 percent remaining. Resets in 2h 43m",
    "Weekly limit, 38 percent remaining. Resets in 3d 12h",
];

pub(super) fn inspect(pid: u32, hwnd: HWND) -> Result<()> {
    // SAFETY: This process has a separate MTA thread. Verify both the process
    // and class of the invisible fixture before making any automation call.
    unsafe {
        let mut owner = 0;
        let mut class = [0; 128];
        assert_ne!(GetWindowThreadProcessId(hwnd, Some(&mut owner)), 0);
        assert_eq!(owner, pid);
        assert_ne!(owner, std::process::id());
        let length = GetClassNameW(hwnd, &mut class) as usize;
        assert_eq!(
            String::from_utf16(&class[..length]).unwrap(),
            "WinPrompt.Accessibility.Test"
        );
        assert!(!IsWindowVisible(hwnd).as_bool());
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    let _apartment = DropGuard::new((), |_| {
        // SAFETY: All client objects are released before balancing this thread's MTA.
        unsafe { CoUninitialize() };
    });

    let client = Client::new(hwnd, pid)?;
    let mut watch = super::events::Watch::new(&client.automation, &client.root)?;
    let compact = client.wait(&[1], None)?;
    // SAFETY: All client references stay on this MTA while the provider STA
    // services requests. The button belongs to the validated private HWND.
    let open = unsafe {
        let button = &compact[0];
        assert_eq!(button.CurrentControlType()?, UIA_ButtonControlTypeId);
        assert_eq!(button.CurrentName()?, "Open WinPrompt");
        // The shell's 127-unit limit must not shorten either UIA property.
        let description = button
            .cast::<IUIAutomationElement6>()?
            .CurrentFullDescription()?;
        assert!(description.len() > 127);
        assert_eq!(description, button.CurrentHelpText()?);
        let text = description.to_string();
        for allowance in ALLOWANCES {
            assert!(text.contains(allowance));
        }
        assert!(text.contains("API · Today · ≈ $12.84"));
        assert_eq!(
            button.CurrentBoundingRectangle()?,
            RECT {
                left: 180,
                top: 140,
                right: 732,
                bottom: 230,
            }
        );

        let pattern: IUIAutomationInvokePattern =
            button.GetCurrentPatternAs(UIA_InvokePatternId)?;
        pattern.Invoke()?;
        pattern
    };

    let summary = client.wait(SUMMARY, Some(2))?;
    client.verify_navigation(&summary)?;
    client.verify_allowances(&summary)?;
    client.select_week(&summary)?;
    let week = client.wait(SUMMARY, Some(11))?;
    watch.wait_for_focus(1);

    // SAFETY: Only inspect the live addresses returned by this client's root.
    // The provider owns logical focus. The widget is never shown or activated.
    unsafe {
        let selected: IUIAutomationSelectionItemPattern =
            week[5].GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
        assert!(selected.CurrentIsSelected()?.as_bool());
        assert!(week[7].CurrentName()?.to_string().contains("6,830,000"));
        assert_eq!(
            week[8].CurrentName()?,
            "7 days, API equivalent, approximately US dollars 70.15"
        );
        week[8].SetFocus()?;
    }

    let focused = client.wait(SUMMARY, Some(5))?;
    watch.wait_for_focus(2);
    invoke(&focused[8])?;
    for (opener, index, section) in [(5, 7, 34), (4, 0, 33), (2, 1, 6)] {
        let order = if opener == 2 { ACCOUNT } else { USAGE };
        let details = client.wait(order, Some(section))?;
        client.verify_navigation(&details)?;
        // SAFETY: These elements are restricted to the current projected detail page.
        unsafe {
            assert_eq!(details[0].CurrentName()?, "Back");
            assert_eq!(
                details[0].CurrentBoundingRectangle()?,
                RECT {
                    left: 100,
                    top: 60,
                    right: 174,
                    bottom: 96
                }
            );
            assert_eq!(details[1].CurrentControlType()?, UIA_TextControlTypeId);
            if opener == 2 {
                assert_eq!(details[1].CurrentName()?, "Account details");
                assert_eq!(details[2].CurrentName()?, "Plan, Plus");
                for (detail, allowance) in details[3..5].iter().zip(ALLOWANCES) {
                    assert_eq!(detail.CurrentName()?, allowance);
                }
            } else {
                assert_eq!(details[1].CurrentName()?, "Usage details · 7 days");
                assert!(details[2].CurrentName()?.to_string().contains("6,830,000"));
                assert!(details[3].CurrentName()?.to_string().contains("$70.15"));
                if opener == 5 {
                    details[2].SetFocus()?;
                    client.wait(USAGE, Some(33))?;
                    watch.wait_for_focus(3);
                }
                for item in &details[2..=3] {
                    assert_eq!(item.CurrentControlType()?, UIA_TextControlTypeId);
                    assert!(item.CurrentIsKeyboardFocusable()?.as_bool());
                    assert!(
                        item.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                            .is_err()
                    );
                }
            }
        }

        invoke(&details[0])?;
        let restored = client.wait(SUMMARY, Some(opener))?;
        invoke(&restored[index])?;
    }

    let compact = client.wait(&[1], None)?;
    // SAFETY: A retained client interface is still a valid COM object. Its
    // disconnected provider must reject actions even when the numeric ID recurs.
    unsafe {
        assert!(open.Invoke().is_err());
        let text = compact[0].CurrentHelpText()?.to_string();
        assert!(text.contains("API · 7 days · ≈ $70.15"));
        assert!(!text.contains("$12.84"));
    }

    invoke(&compact[0])?;
    let small = client.wait(SUMMARY, Some(2))?;
    client.verify_scrolling(&small)?;
    client.verify_resize(hwnd, &small[8])?;
    watch.verify();
    client.verify_large_text(hwnd, &small)?;

    // SAFETY: Post a payload-free fixture message to the validated HWND only.
    // Keep the event listener and client references alive through detachment.
    unsafe {
        let cost: IUIAutomationInvokePattern = small[8].GetCurrentPatternAs(UIA_InvokePatternId)?;
        let scroll: IUIAutomationScrollPattern =
            client.root.GetCurrentPatternAs(UIA_ScrollPatternId)?;
        PostMessageW(Some(hwnd), super::DETACH, WPARAM(0), LPARAM(0))?;
        let deadline = Instant::now() + Duration::from_secs(3);
        // A pattern getter can substitute default values for missing data.
        // Check a no-op method and the retained elements for the actual HRESULT.
        let failure = loop {
            if let Err(error) = scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_NoAmount) {
                break error;
            }
            assert!(Instant::now() < deadline, "provider did not disconnect");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(failure.code().0 as u32, UIA_E_ELEMENTNOTAVAILABLE);
        assert_eq!(small[8].CurrentName().unwrap_err().code(), failure.code());
        assert_eq!(
            client.root.CurrentAutomationId().unwrap_err().code(),
            failure.code()
        );
        assert_eq!(cost.Invoke().unwrap_err().code(), failure.code());
    }
    Ok(())
}

struct Snapshot {
    ids: Vec<u32>,
    focus: Vec<u32>,
    elements: Vec<IUIAutomationElement>,
}

struct Client {
    automation: IUIAutomation6,
    root: IUIAutomationElement,
    all: IUIAutomationCondition,
}

impl Client {
    fn new(hwnd: HWND, pid: u32) -> Result<Self> {
        // SAFETY: The caller initialized this MTA and checked the hidden HWND.
        // Query this window directly instead of starting from the desktop root.
        unsafe {
            let automation: IUIAutomation6 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            let root = automation.ElementFromHandle(hwnd)?;
            assert_eq!(root.CurrentAutomationId()?, "WinPrompt");
            assert_eq!(root.CurrentProcessId()? as u32, pid);
            assert_eq!(root.CurrentNativeWindowHandle()?, hwnd);
            let all = automation.CreateTrueCondition()?;

            Ok(Self {
                automation,
                root,
                all,
            })
        }
    }

    fn wait(&self, order: &[u32], focus: Option<u32>) -> Result<Vec<IUIAutomationElement>> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            // A logical focus change may occur between property reads. Retry
            // the entire snapshot until both structure and focus agree.
            match self.children() {
                Ok(snapshot) if snapshot.ids == order && snapshot.focus == focus.as_slice() => {
                    return Ok(snapshot.elements);
                }
                Ok(snapshot) if Instant::now() >= deadline => {
                    panic!(
                        "expected {order:?}/{focus:?}, received {:?}/{:?}",
                        snapshot.ids, snapshot.focus
                    );
                }
                Err(error) if Instant::now() >= deadline => return Err(error),
                _ => {}
            }

            // Invoke and SetFocus enqueue requests. Only this bounded test waits.
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn children(&self) -> Result<Snapshot> {
        let mut ids = Vec::new();
        let mut focus = Vec::new();
        let mut elements = Vec::new();

        // SAFETY: All interfaces were acquired on this MTA. Only query immediate
        // children of the fixture and retain references through the comparison.
        unsafe {
            let controls = self.root.FindAll(TreeScope_Children, &self.all)?;
            for index in 0..controls.Length()? {
                let element = controls.GetElement(index)?;
                let name = element.CurrentAutomationId()?.to_string();
                let id = name.strip_prefix("WinPrompt.").unwrap().parse().unwrap();
                ids.push(id);
                if element.CurrentHasKeyboardFocus()?.as_bool() {
                    focus.push(id);
                }
                elements.push(element);
            }
        }

        Ok(Snapshot {
            ids,
            focus,
            elements,
        })
    }

    fn verify_navigation(&self, children: &[IUIAutomationElement]) -> Result<()> {
        // SAFETY: Compare only references to this root and its immediate children.
        unsafe {
            let walker = self.automation.ControlViewWalker()?;
            let first = walker.GetFirstChildElement(&self.root)?;
            let last = walker.GetLastChildElement(&self.root)?;
            let parent = walker.GetParentElement(&first)?;
            assert!(
                self.automation
                    .CompareElements(&self.root, &parent)?
                    .as_bool()
            );
            assert!(
                self.automation
                    .CompareElements(&children[0], &first)?
                    .as_bool()
            );
            assert!(
                self.automation
                    .CompareElements(children.last().unwrap(), &last)?
                    .as_bool()
            );

            for pair in children.windows(2) {
                let next = walker.GetNextSiblingElement(&pair[0])?;
                let prev = walker.GetPreviousSiblingElement(&pair[1])?;
                assert!(self.automation.CompareElements(&next, &pair[1])?.as_bool());
                assert!(self.automation.CompareElements(&prev, &pair[0])?.as_bool());
            }
        }
        Ok(())
    }

    fn verify_allowances(&self, children: &[IUIAutomationElement]) -> Result<()> {
        // SAFETY: Each element and read-only pattern lives on this initialized MTA.
        unsafe {
            assert_eq!(
                children[0].CurrentName()?,
                "Account details · ChatGPT · Plus"
            );
            assert_eq!(
                children[0].CurrentBoundingRectangle()?,
                RECT {
                    left: 210,
                    top: 170,
                    right: 386,
                    bottom: 224,
                }
            );
            assert_eq!(children[1].CurrentName()?, "Collapse");

            for (child, remaining) in children[2..4].iter().zip([74.0, 38.0]) {
                assert_eq!(child.CurrentControlType()?, UIA_ProgressBarControlTypeId);
                assert!(!child.CurrentIsKeyboardFocusable()?.as_bool());
                let range: IUIAutomationRangeValuePattern =
                    child.GetCurrentPatternAs(UIA_RangeValuePatternId)?;
                assert!(range.CurrentIsReadOnly()?.as_bool());
                assert_eq!(
                    (
                        range.CurrentMinimum()?,
                        range.CurrentMaximum()?,
                        range.CurrentValue()?
                    ),
                    (0.0, 100.0, remaining)
                );
            }
        }
        Ok(())
    }

    fn verify_scrolling(&self, children: &[IUIAutomationElement]) -> Result<()> {
        // SAFETY: Only the fixture's pane and descendants are addressed. No
        // operating-system scroll input is posted to any window.
        unsafe {
            let scroll: IUIAutomationScrollPattern =
                self.root.GetCurrentPatternAs(UIA_ScrollPatternId)?;
            assert!(!scroll.CurrentHorizontallyScrollable()?.as_bool());
            assert_eq!(scroll.CurrentHorizontalViewSize()?, 100.0);
            assert_eq!(
                scroll.CurrentHorizontalScrollPercent()?,
                UIA_ScrollPatternNoScroll
            );
            assert!(scroll.CurrentVerticallyScrollable()?.as_bool());
            assert_eq!(scroll.CurrentVerticalScrollPercent()?, 0.0);
            assert!((scroll.CurrentVerticalViewSize()? - 15800.0 / 324.0).abs() < 0.01);

            let header = children[0].CurrentBoundingRectangle()?;
            assert_eq!(
                header,
                RECT {
                    left: -820,
                    top: -520,
                    right: -585,
                    bottom: -448
                }
            );
            let cost = &children[8];
            assert!(cost.CurrentIsOffscreen()?.as_bool());
            let item: IUIAutomationScrollItemPattern =
                cost.GetCurrentPatternAs(UIA_ScrollItemPatternId)?;

            let wait = |offset: f64| -> Result<()> {
                let deadline = Instant::now() + Duration::from_secs(3);
                while (scroll.CurrentVerticalScrollPercent()? - offset * 100.0 / 166.0).abs() > 0.01
                {
                    assert!(Instant::now() < deadline, "scroll to {offset} timed out");
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(())
            };
            scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement)?;
            wait(32.0)?;
            scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0)?;
            wait(166.0)?;
            assert!(!cost.CurrentIsOffscreen()?.as_bool());
            assert_eq!(
                cost.CurrentBoundingRectangle()?,
                RECT {
                    left: -484,
                    top: -244,
                    right: -160,
                    bottom: -140
                }
            );
            assert_eq!(children[0].CurrentBoundingRectangle()?, header);
            scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 0.0)?;
            wait(0.0)?;
            assert!(cost.CurrentIsOffscreen()?.as_bool());
            item.ScrollIntoView()?;
            wait(162.0)?;
            assert!(!cost.CurrentIsOffscreen()?.as_bool());
            assert_eq!(
                cost.CurrentBoundingRectangle()?,
                RECT {
                    left: -484,
                    top: -236,
                    right: -160,
                    bottom: -132
                }
            );
        }
        Ok(())
    }

    fn verify_resize(&self, hwnd: HWND, cost: &IUIAutomationElement) -> Result<()> {
        // SAFETY: The fixture handles this message on its private desktop.
        // Query the same live references through both synthetic resizes.
        unsafe {
            for small in [false, true] {
                PostMessageW(Some(hwnd), super::RESIZE, WPARAM(0), LPARAM(0))?;
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    let scroll = self
                        .root
                        .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId);
                    let item = cost.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(
                        UIA_ScrollItemPatternId,
                    );
                    if scroll.is_ok() == small
                        && item.is_ok() == small
                        && cost.CurrentIsOffscreen()?.as_bool() == small
                    {
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "scroll patterns did not track resize"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
        Ok(())
    }

    fn verify_large_text(&self, hwnd: HWND, children: &[IUIAutomationElement]) -> Result<()> {
        // SAFETY: The private fixture changes only its own layout. The same
        // validated provider references survive every synthetic scale change.
        unsafe {
            for percent in super::DISPLAY_PERCENT {
                let px = |dip: f32| (dip * percent as f32 / 100.0).round() as i32;
                let bounds = RECT {
                    left: -860,
                    top: -560,
                    right: -860 + px(320.0),
                    bottom: -560 + px(234.0),
                };
                PostMessageW(Some(hwnd), super::LARGE_TEXT, WPARAM(percent), LPARAM(0))?;
                let deadline = Instant::now() + Duration::from_secs(3);
                while self.root.CurrentBoundingRectangle()? != bounds {
                    assert!(Instant::now() < deadline, "display resize timed out");
                    thread::sleep(Duration::from_millis(10));
                }

                let collapse = children[1].CurrentBoundingRectangle()?;
                assert_eq!(collapse.left, bounds.left + px(264.0));
                assert_eq!(collapse.right, bounds.left + px(300.0));
                assert!((collapse.bottom - collapse.top - px(36.0)).abs() <= 1);
                for (index, id) in [(5, 11), (8, 5)] {
                    children[index].SetFocus()?;
                    let focused = self.wait(SUMMARY, Some(id))?;

                    let target = focused[index].CurrentBoundingRectangle()?;
                    assert!(!focused[index].CurrentIsOffscreen()?.as_bool());
                    assert_eq!(target.left, bounds.left + px(26.0));
                    assert_eq!(target.right, bounds.left + px(294.0));
                    assert!(target.top > collapse.bottom);
                    assert!(target.bottom <= bounds.bottom - px(16.0));
                    assert!(target.bottom - target.top >= px(44.0));
                    assert_eq!(children[1].CurrentBoundingRectangle()?, collapse);
                }
                children[0].SetFocus()?;
                self.wait(SUMMARY, Some(2))?;
            }
        }
        Ok(())
    }

    fn select_week(&self, children: &[IUIAutomationElement]) -> Result<()> {
        // SAFETY: The period group and its radios belong to the same current view.
        unsafe {
            let selection: IUIAutomationSelectionPattern =
                self.root.GetCurrentPatternAs(UIA_SelectionPatternId)?;
            let current = selection.GetCurrentSelection()?;
            assert_eq!(current.Length()?, 1);
            assert_eq!(current.GetElement(0)?.CurrentName()?, "Today");

            let week = &children[5];
            assert_eq!(week.CurrentControlType()?, UIA_RadioButtonControlTypeId);
            let radio: IUIAutomationSelectionItemPattern =
                week.GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
            assert!(!radio.CurrentIsSelected()?.as_bool());
            let group = radio.CurrentSelectionContainer()?;
            assert!(
                self.automation
                    .CompareElements(&group, &self.root)?
                    .as_bool()
            );
            radio.Select()
        }
    }
}

fn invoke(element: &IUIAutomationElement) -> Result<()> {
    // SAFETY: Each call borrows a retained client element on the original MTA.
    unsafe {
        let pattern: IUIAutomationInvokePattern =
            element.GetCurrentPatternAs(UIA_InvokePatternId)?;
        pattern.Invoke()
    }
}

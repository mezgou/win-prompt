//! Subscriptions are scoped to one validated synthetic root, never the desktop.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IUIAutomation6, IUIAutomationElement, IUIAutomationEventHandler,
    IUIAutomationEventHandler_Impl, IUIAutomationEventHandlerGroup,
    IUIAutomationNotificationEventHandler, IUIAutomationNotificationEventHandler_Impl,
    IUIAutomationPropertyChangedEventHandler, IUIAutomationStructureChangedEventHandler,
    IUIAutomationStructureChangedEventHandler_Impl, NotificationKind, NotificationKind_Other,
    NotificationProcessing, NotificationProcessing_MostRecent, StructureChangeType,
    StructureChangeType_ChildrenInvalidated, TreeScope_Children, TreeScope_Element,
    UIA_BoundingRectanglePropertyId, UIA_EVENT_ID, UIA_HasKeyboardFocusPropertyId,
    UIA_IsOffscreenPropertyId, UIA_IsScrollItemPatternAvailablePropertyId, UIA_PROPERTY_ID,
    UIA_ScrollVerticalScrollPercentPropertyId, UIA_SelectionItem_ElementSelectedEventId,
    UIA_SelectionItemIsSelectedPropertyId,
};
use windows_core::{
    BSTR, ComObject, IUnknown, IUnknown_Vtbl, Interface, Ref, Result, implement, interface,
};

// SAFETY: IUIAutomationPropertyChangedEventHandler has one callback after IUnknown.
// The 0.62.2 generated thunk drops its by-value VARIANT, clearing UIA's borrowed
// SAFEARRAY a second time for bounding rectangles. ManuallyDrop keeps the SDK ABI
// and leaves the input's ownership with UIA. The sender is borrowed and unused.
#[interface("40cd37d4-c756-4b0c-8c6f-bddfeeb13b50")]
unsafe trait PropertyChanged: IUnknown {
    fn changed(
        &self,
        sender: *mut c_void,
        id: UIA_PROPERTY_ID,
        value: ManuallyDrop<VARIANT>,
    ) -> Result<()>;
}

#[derive(Debug)]
enum Change {
    Tree,
    Selection,
    Status,
    Revealed,
    Selected(bool),
    Focused(bool),
    Offscreen(bool),
    ScrollItem(bool),
    Bounds,
    Unexpected,
}

#[implement(
    IUIAutomationEventHandler,
    IUIAutomationNotificationEventHandler,
    IUIAutomationStructureChangedEventHandler,
    PropertyChanged
)]
struct Listener(Sender<Change>);

impl IUIAutomationEventHandler_Impl for Listener_Impl {
    fn HandleAutomationEvent(&self, _: Ref<IUIAutomationElement>, id: UIA_EVENT_ID) -> Result<()> {
        if id == UIA_SelectionItem_ElementSelectedEventId {
            let _ = self.0.send(Change::Selection);
        }
        Ok(())
    }
}

impl IUIAutomationStructureChangedEventHandler_Impl for Listener_Impl {
    fn HandleStructureChangedEvent(
        &self,
        _: Ref<IUIAutomationElement>,
        kind: StructureChangeType,
        _: *const SAFEARRAY,
    ) -> Result<()> {
        if kind == StructureChangeType_ChildrenInvalidated {
            let _ = self.0.send(Change::Tree);
        }
        Ok(())
    }
}

impl PropertyChanged_Impl for Listener_Impl {
    unsafe fn changed(
        &self,
        _: *mut c_void,
        id: UIA_PROPERTY_ID,
        value: ManuallyDrop<VARIANT>,
    ) -> Result<()> {
        let value = &*value;
        let change = if id == UIA_SelectionItemIsSelectedPropertyId {
            Change::Selected(bool::try_from(value)?)
        } else if id == UIA_HasKeyboardFocusPropertyId {
            Change::Focused(bool::try_from(value)?)
        } else if id == UIA_IsOffscreenPropertyId {
            Change::Offscreen(bool::try_from(value)?)
        } else if id == UIA_IsScrollItemPatternAvailablePropertyId {
            Change::ScrollItem(bool::try_from(value)?)
        } else if id == UIA_BoundingRectanglePropertyId {
            Change::Bounds
        } else if id == UIA_ScrollVerticalScrollPercentPropertyId
            && (f64::try_from(value)? - 16200.0 / 166.0).abs() < 0.01
        {
            Change::Revealed
        } else {
            return Ok(());
        };
        let _ = self.0.send(change);
        Ok(())
    }
}

impl IUIAutomationNotificationEventHandler_Impl for Listener_Impl {
    fn HandleNotificationEvent(
        &self,
        _: Ref<IUIAutomationElement>,
        kind: NotificationKind,
        processing: NotificationProcessing,
        message: &BSTR,
        activity: &BSTR,
    ) -> Result<()> {
        let expected = kind == NotificationKind_Other
            && processing == NotificationProcessing_MostRecent
            && message == super::STATUS
            && activity == "WinPrompt.Status";
        let _ = self.0.send(if expected {
            Change::Status
        } else {
            Change::Unexpected
        });
        Ok(())
    }
}

pub(super) struct Watch<'a> {
    automation: &'a IUIAutomation6,
    root: &'a IUIAutomationElement,
    group: IUIAutomationEventHandlerGroup,
    received: Receiver<Change>,
    observed: Observed,
}

#[derive(Debug, Default)]
struct Observed {
    trees: usize,
    selection: usize,
    status: usize,
    revealed: usize,
    selected: [usize; 2],
    focused: [usize; 2],
    offscreen: [usize; 2],
    scroll_item: [usize; 2],
    bounds: usize,
}

impl Observed {
    fn record(&mut self, change: Change) {
        match change {
            Change::Tree => self.trees += 1,
            Change::Selection => self.selection += 1,
            Change::Status => self.status += 1,
            Change::Revealed => self.revealed += 1,
            Change::Selected(value) => self.selected[usize::from(value)] += 1,
            Change::Focused(value) => self.focused[usize::from(value)] += 1,
            Change::Offscreen(value) => self.offscreen[usize::from(value)] += 1,
            Change::ScrollItem(value) => self.scroll_item[usize::from(value)] += 1,
            Change::Bounds => self.bounds += 1,
            Change::Unexpected => panic!("unexpected status"),
        }
    }
}

impl<'a> Watch<'a> {
    pub(super) fn new(
        automation: &'a IUIAutomation6,
        root: &'a IUIAutomationElement,
    ) -> Result<Self> {
        let (sender, received) = mpsc::channel();
        let listener = ComObject::new(Listener(sender));
        let properties: IUIAutomationPropertyChangedEventHandler =
            listener.to_interface::<PropertyChanged>().cast()?;

        // SAFETY: The MTA retains the synthetic root throughout the subscription.
        // UIA retains the callback objects. No callback borrows the client or UI.
        unsafe {
            let group = automation.CreateEventHandlerGroup()?;
            group.AddAutomationEventHandler(
                UIA_SelectionItem_ElementSelectedEventId,
                TreeScope_Children,
                None,
                &listener.to_interface::<IUIAutomationEventHandler>(),
            )?;
            group.AddStructureChangedEventHandler(
                TreeScope_Element,
                None,
                &listener.to_interface::<IUIAutomationStructureChangedEventHandler>(),
            )?;
            group.AddNotificationEventHandler(
                TreeScope_Element,
                None,
                &listener.to_interface::<IUIAutomationNotificationEventHandler>(),
            )?;
            group.AddPropertyChangedEventHandler(
                TreeScope_Element,
                None,
                &properties,
                &[UIA_ScrollVerticalScrollPercentPropertyId],
            )?;
            group.AddPropertyChangedEventHandler(
                TreeScope_Children,
                None,
                &properties,
                &[
                    UIA_SelectionItemIsSelectedPropertyId,
                    UIA_HasKeyboardFocusPropertyId,
                    UIA_IsOffscreenPropertyId,
                    UIA_IsScrollItemPatternAvailablePropertyId,
                    UIA_BoundingRectanglePropertyId,
                ],
            )?;
            automation.AddEventHandlerGroup(root, &group)?;
            Ok(Self {
                automation,
                root,
                group,
                received,
                observed: Observed::default(),
            })
        }
    }

    // UIA can deliver callbacks after a synchronous property read has already
    // observed the new state. Keep each sending fragment alive until delivery.
    pub(super) fn wait_for_focus(&mut self, transitions: usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.observed.selection == 0
            || self.observed.selected.contains(&0)
            || self
                .observed
                .focused
                .iter()
                .any(|&count| count < transitions)
        {
            let timeout = deadline.saturating_duration_since(Instant::now());
            let change = self.received.recv_timeout(timeout).unwrap_or_else(|error| {
                panic!(
                    "UIA transition {transitions} incomplete ({error}): {:?}",
                    self.observed
                )
            });
            self.observed.record(change);
        }
    }

    pub(super) fn verify(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let seen = &mut self.observed;
        loop {
            let mut timeout = deadline.saturating_duration_since(Instant::now());
            // After the last scroll, drain any duplicate notifications already in flight.
            if seen.revealed > 0
                && seen.scroll_item == [9, 9]
                && seen.trees == 9
                && seen.status == 1
            {
                timeout = timeout.min(Duration::from_millis(100));
            }
            let Ok(change) = self.received.recv_timeout(timeout) else {
                break;
            };
            seen.record(change);
        }
        assert_eq!(seen.trees, 9);
        assert_eq!(seen.selection, 1);
        assert_eq!(seen.status, 1);
        assert_eq!(seen.revealed, 1);
        assert_eq!(seen.selected, [1, 1]);
        assert_eq!(seen.focused, [3, 3]);
        assert_eq!(seen.scroll_item, [9, 9]);
        assert!(seen.offscreen.iter().all(|count| *count > 0));
        assert!(seen.bounds > 0);
    }
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        // SAFETY: Unsubscribe on the same MTA before releasing the root or handler group.
        let _ = unsafe {
            self.automation
                .RemoveEventHandlerGroup(self.root, &self.group)
        };
    }
}

#[test]
fn property_callback_preserves_the_callers_variant_reference() -> Result<()> {
    super::desktop::create(|_| {
        let (sender, _received) = mpsc::channel();
        let listener = ComObject::new(Listener(sender.clone()));
        let handler: IUIAutomationPropertyChangedEventHandler = listener.cast()?;
        let mut payload = ComObject::new(Listener(sender));
        // Use a counted object to detect a premature VariantClear without
        // touching freed memory or dropping a second copy on assertion failure.
        let value = ManuallyDrop::new(VARIANT::from(payload.to_interface::<IUnknown>()));
        assert!(payload.get_mut().is_none());

        // SAFETY: Invoke the SDK interface locally. This callback ignores its sender
        // and unmapped property IDs. The input variant is borrowed for this call.
        unsafe { handler.HandlePropertyChangedEvent(None, UIA_PROPERTY_ID(0), &value)? };

        assert!(payload.get_mut().is_none());
        drop(ManuallyDrop::into_inner(value));
        assert!(payload.get_mut().is_some());
        Ok(())
    })
}

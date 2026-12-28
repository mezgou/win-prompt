use std::ptr;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Variant::{InitVariantFromDoubleArray, VARIANT};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, NotificationKind_Other, NotificationProcessing_MostRecent,
    StructureChangeType_ChildrenInvalidated, UIA_AutomationFocusChangedEventId,
    UIA_BoundingRectanglePropertyId, UIA_EVENT_ID, UIA_HasKeyboardFocusPropertyId,
    UIA_IsOffscreenPropertyId, UIA_IsScrollItemPatternAvailablePropertyId,
    UIA_IsScrollPatternAvailablePropertyId, UIA_IsSelectionPatternAvailablePropertyId,
    UIA_NamePropertyId, UIA_PROPERTY_ID, UIA_RangeValueValuePropertyId, UIA_ScrollPatternNoScroll,
    UIA_ScrollVerticalScrollPercentPropertyId, UIA_ScrollVerticalViewSizePropertyId,
    UIA_ScrollVerticallyScrollablePropertyId, UIA_SelectionIsSelectionRequiredPropertyId,
    UIA_SelectionItem_ElementSelectedEventId, UIA_SelectionItemIsSelectedPropertyId,
    UiaClientsAreListening, UiaDisconnectProvider, UiaRaiseAutomationEvent,
    UiaRaiseAutomationPropertyChangedEvent, UiaRaiseNotificationEvent,
    UiaRaiseStructureChangedEvent, UiaReturnRawElementProvider,
};
use windows_core::BSTR;

use super::provider::{Entry, View};
use super::{Role, Viewport, offscreen};

pub(super) fn retire(previous: &View, current: &View) {
    for old in &previous.entries {
        if current.entry(&old.child.element).is_none()
            && let Ok(provider) = old.provider()
        {
            disconnect_provider(&provider);
        }
    }
}

pub(super) fn publish(previous: &View, current: &View) {
    // SAFETY: Takes no inputs and only queries the UIA service's current listener state.
    if !unsafe { UiaClientsAreListening() }.as_bool() {
        return;
    }

    let same_order = previous.entries.len() == current.entries.len()
        && previous
            .entries
            .iter()
            .zip(&current.entries)
            .all(|(old, new)| ptr::eq(&old.child.element, &new.child.element));
    let Ok(root) = current.provider() else {
        return;
    };
    if !same_order {
        // SAFETY: ChildrenInvalidated takes no child runtime ID. The root is published,
        // retained during the call, and no UI or mailbox lock is held.
        let _ = unsafe {
            UiaRaiseStructureChangedEvent(
                &root,
                StructureChangeType_ChildrenInvalidated,
                ptr::null_mut(),
                0,
            )
        };
    }

    geometry(&root, previous.bounds, current.bounds);
    scroll(&root, previous.viewport, current.viewport);
    property(
        &root,
        UIA_IsSelectionPatternAvailablePropertyId,
        previous.has_group(),
        current.has_group(),
    );
    property(
        &root,
        UIA_SelectionIsSelectionRequiredPropertyId,
        previous.selected().is_some(),
        current.selected().is_some(),
    );

    for node in &current.entries {
        if let Some(old) = previous.entry(&node.child.element) {
            changed(old, node, previous, current);
        }
    }

    if let Some(id) = current.focus
        && let Some(target) = current.find(id)
        && (previous.focus != current.focus || previous.entry(&target.child.element).is_none())
    {
        raise(target, UIA_AutomationFocusChangedEventId);
    }

    // Reappearing after an automatic hide must not interrupt the user.
    if !previous.entries.is_empty()
        && previous.status != current.status
        && let Some(status) = current
            .status
            .as_deref()
            .filter(|status| !status.is_empty())
    {
        // SAFETY: The root and owned BSTR arguments are valid through the synchronous
        // call. Using one activity ID coalesces obsolete status announcements.
        let _ = unsafe {
            UiaRaiseNotificationEvent(
                &root,
                NotificationKind_Other,
                NotificationProcessing_MostRecent,
                &BSTR::from(status),
                &BSTR::from("WinPrompt.Status"),
            )
        };
    }
}

fn raise(entry: &Entry, event: UIA_EVENT_ID) {
    if let Ok(provider) = entry.provider() {
        // SAFETY: This live provider is strongly held throughout the call. Event IDs
        // here are limited to focus and selection, neither of which takes a payload.
        let _ = unsafe { UiaRaiseAutomationEvent(&provider, event) };
    }
}

fn changed(old: &Entry, new: &Entry, previous: &View, current: &View) {
    let (before, after) = (&old.item, &new.item);
    let had_focus = previous.focus == Some(before.id);
    let has_focus = current.focus == Some(after.id);
    if before.bounds == after.bounds
        && before.role == after.role
        && before.name == after.name
        && had_focus == has_focus
        && previous.viewport.is_some() == current.viewport.is_some()
    {
        return;
    }
    let Ok(provider) = new.provider() else {
        return;
    };

    geometry(&provider, before.bounds, after.bounds);
    property(
        &provider,
        UIA_IsScrollItemPatternAvailablePropertyId,
        previous.viewport.is_some(),
        current.viewport.is_some(),
    );
    property(
        &provider,
        UIA_HasKeyboardFocusPropertyId,
        had_focus,
        has_focus,
    );
    // Keep changing reset captions queryable without speaking every tick.
    if after.role.focusable() {
        property(
            &provider,
            UIA_NamePropertyId,
            before.name.as_str(),
            after.name.as_str(),
        );
    }
    match (before.role, after.role) {
        (Role::Radio(was_selected), Role::Radio(selected)) if was_selected != selected => {
            property(
                &provider,
                UIA_SelectionItemIsSelectedPropertyId,
                was_selected,
                selected,
            );
            if selected {
                raise(new, UIA_SelectionItem_ElementSelectedEventId);
            }
        }
        (Role::Range(old), Role::Range(new)) => {
            property(
                &provider,
                UIA_RangeValueValuePropertyId,
                f64::from(old),
                f64::from(new),
            );
        }
        _ => {}
    }
}

fn scroll(provider: &IRawElementProviderSimple, old: Option<Viewport>, new: Option<Viewport>) {
    if old.is_none() && new.is_none() {
        return;
    }
    property(
        provider,
        UIA_IsScrollPatternAvailablePropertyId,
        old.is_some(),
        new.is_some(),
    );
    property(
        provider,
        UIA_ScrollVerticallyScrollablePropertyId,
        old.is_some(),
        new.is_some(),
    );
    property(
        provider,
        UIA_ScrollVerticalViewSizePropertyId,
        old.map_or(100.0, Viewport::view_size),
        new.map_or(100.0, Viewport::view_size),
    );
    property(
        provider,
        UIA_ScrollVerticalScrollPercentPropertyId,
        old.map_or(UIA_ScrollPatternNoScroll, Viewport::percent),
        new.map_or(UIA_ScrollPatternNoScroll, Viewport::percent),
    );
}

fn geometry(provider: &IRawElementProviderSimple, old: RECT, new: RECT) {
    if old == new {
        return;
    }
    property(
        provider,
        UIA_IsOffscreenPropertyId,
        offscreen(old),
        offscreen(new),
    );
    let rect = |bounds: RECT| {
        let left = f64::from(bounds.left);
        let top = f64::from(bounds.top);
        let width = f64::from(bounds.right) - left;
        let height = f64::from(bounds.bottom) - top;
        // SAFETY: Windows copies all four doubles before returning an owned
        // VT_ARRAY | VT_R8. Dropping VARIANT releases its SAFEARRAY.
        unsafe { InitVariantFromDoubleArray(&[left, top, width, height]) }
    };
    if let (Ok(before), Ok(after)) = (rect(old), rect(new)) {
        notify(provider, UIA_BoundingRectanglePropertyId, before, after);
    }
}

fn property<T: Into<VARIANT> + PartialEq>(
    provider: &IRawElementProviderSimple,
    id: UIA_PROPERTY_ID,
    old: T,
    new: T,
) {
    if old != new {
        notify(provider, id, old.into(), new.into());
    }
}

fn notify(provider: &IRawElementProviderSimple, id: UIA_PROPERTY_ID, old: VARIANT, new: VARIANT) {
    // SAFETY: Both typed variants and the retained provider remain alive
    // through this synchronous call. The mailbox is unlocked.
    let _ = unsafe { UiaRaiseAutomationPropertyChangedEvent(provider, id, &old, &new) };
}

pub(super) fn disconnect(hwnd: HWND, view: &View) {
    for entry in &view.entries {
        if let Ok(provider) = entry.provider() {
            disconnect_provider(&provider);
        }
    }
    if let Ok(root) = view.provider() {
        disconnect_provider(&root);
    }

    // SAFETY: Owner-thread teardown of this window. Zero parameters and a null
    // provider release the UIA/MSAA event map associated with this HWND.
    let _ = unsafe { UiaReturnRawElementProvider(hwnd, WPARAM(0), LPARAM(0), None) };
}

fn disconnect_provider(provider: &IRawElementProviderSimple) {
    // SAFETY: The retiring provider and its identity are live for this call.
    // The window owner runs this outside synchronous window messages.
    let result = unsafe { UiaDisconnectProvider(provider) };
    // A native cleanup failure must never panic during application teardown.
    // Check the HRESULT in fixtures, including when a client still owns the item.
    #[cfg(test)]
    if !std::thread::panicking() {
        result.expect("disconnect the synthetic provider before retiring its identity");
    }
    #[cfg(not(test))]
    let _ = result;
}

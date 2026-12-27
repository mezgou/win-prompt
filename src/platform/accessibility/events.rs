use std::ptr;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, NotificationKind_Other, NotificationProcessing_MostRecent,
    StructureChangeType_ChildrenInvalidated, UIA_AutomationFocusChangedEventId, UIA_EVENT_ID,
    UIA_RangeValueValuePropertyId, UIA_SelectionItem_ElementSelectedEventId,
    UiaClientsAreListening, UiaDisconnectProvider, UiaRaiseAutomationEvent,
    UiaRaiseAutomationPropertyChangedEvent, UiaRaiseNotificationEvent,
    UiaRaiseStructureChangedEvent, UiaReturnRawElementProvider,
};
use windows_core::BSTR;

use super::Role;
use super::provider::{Entry, View};

pub(super) fn publish(previous: &View, current: &View) {
    for old in &previous.entries {
        if !current.contains(&old.child.element)
            && let Ok(provider) = old.provider()
        {
            disconnect_provider(&provider);
        }
    }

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
    if !same_order && let Ok(root) = current.provider() {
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

    for node in &current.entries {
        let before = previous.find(node.item.id).map(|old| old.item.role);
        match (before, node.item.role) {
            (Some(Role::Radio(false)), Role::Radio(true)) => {
                raise(node, UIA_SelectionItem_ElementSelectedEventId);
            }
            (Some(Role::Range(old)), Role::Range(new)) if old != new => {
                range_changed(node, old, new);
            }
            _ => {}
        }
    }

    if let Some(id) = current.focus
        && let Some(target) = current.find(id)
        && (previous.focus != current.focus || !previous.contains(&target.child.element))
    {
        raise(target, UIA_AutomationFocusChangedEventId);
    }

    if previous.status != current.status
        && let Some(status) = current
            .status
            .as_deref()
            .filter(|status| !status.is_empty())
        && let Ok(root) = current.provider()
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

fn range_changed(entry: &Entry, old: u8, new: u8) {
    if let Ok(provider) = entry.provider() {
        // SAFETY: The property takes two VT_R8 values. Both variants and the retained
        // provider stay alive for the entire call and no mutable state is borrowed.
        let _ = unsafe {
            UiaRaiseAutomationPropertyChangedEvent(
                &provider,
                UIA_RangeValueValuePropertyId,
                &f64::from(old).into(),
                &f64::from(new).into(),
            )
        };
    }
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
    // SAFETY: The old provider has been detached and remains alive for this call.
    // The window owner runs this outside synchronous window messages.
    let _ = unsafe { UiaDisconnectProvider(provider) };
}

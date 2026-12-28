use std::collections::VecDeque;

use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, BS_DEFPUSHBUTTON, BS_TYPEMASK, DM_GETDEFID, ES_READONLY, GWL_STYLE, GetWindowLongW,
    IsWindow, IsWindowVisible, SendMessageW, WM_KEYDOWN,
};

use super::*;
use crate::platform::window::EVENTS;

fn next() -> Option<Event> {
    EVENTS.with_borrow_mut(VecDeque::pop_front)
}

impl Host {
    /// Exercise only the own-process confirmation on a private test desktop.
    pub(crate) fn answer_test_review(&self, accept: bool) -> Result<()> {
        let dialog = self.review.as_ref().unwrap().0;
        // SAFETY: Both windows and the child controls belong to this STA.
        // The button message cannot direct input at another application.
        unsafe {
            assert!(IsWindowVisible(dialog).as_bool());
            assert!(!IsWindowVisible(self.widget()).as_bool());
            let default = SendMessageW(dialog, DM_GETDEFID, None, None);
            assert_eq!(default.0 as u16, IDCANCEL.0 as u16);
            let id = if accept { ACTION } else { IDCANCEL.0 };
            let button = GetDlgItem(Some(dialog), id)?;
            assert!(IsWindowEnabled(button).as_bool());
            SendMessageW(button, BM_CLICK, None, None);
        }
        Ok(())
    }
}

#[test]
fn hidden_dialog_defaults_to_cancel_and_delivers_only_enabled_actions() -> Result<()> {
    let dialog = Dialog::new(None)?;
    let handle = dialog.0;
    dialog.update(1, "WinPrompt", "Checking the folder…", None)?;

    // SAFETY: All controls belong to our own hidden dialog. BM_CLICK addresses
    // individual controls without injecting input into the interactive desktop.
    let action = unsafe {
        assert!(!IsWindowVisible(handle).as_bool());
        let cancel = GetDlgItem(Some(handle), IDCANCEL.0)?;
        let action = GetDlgItem(Some(handle), ACTION)?;
        let body = GetDlgItem(Some(handle), BODY)?;
        let default = SendMessageW(handle, DM_GETDEFID, None, None);
        assert_eq!(default.0 as u16, IDCANCEL.0 as u16);
        assert_eq!(
            GetWindowLongW(cancel, GWL_STYLE) & BS_TYPEMASK,
            BS_DEFPUSHBUTTON
        );
        assert_ne!(GetWindowLongW(body, GWL_STYLE) & ES_READONLY, 0);
        assert!(!IsWindowEnabled(action).as_bool());
        SendMessageW(
            handle,
            WM_COMMAND,
            Some(WPARAM(ACTION as usize)),
            Some(LPARAM(action.0 as isize)),
        );
        assert!(next().is_none());
        SendMessageW(cancel, BM_CLICK, None, None);
        assert!(matches!(next(), Some(Event::Review(1, false))));
        action
    };

    let disclosure = format!(
        "History folder\r\nC:\\Synthetic\\{}R&D💻\\session",
        "a\\".repeat(800)
    );
    dialog.update(2, "WinPrompt", &disclosure, Some("Enable local history"))?;

    // SAFETY: The same dialog and button are alive. A scalar command without
    // the correct sender cannot accept a disclosure.
    unsafe {
        assert!(IsWindowEnabled(action).as_bool());
        SendMessageW(handle, WM_COMMAND, Some(WPARAM(ACTION as usize)), None);
        assert!(next().is_none());
        SendMessageW(action, BM_CLICK, None, None);
        assert!(matches!(next(), Some(Event::Review(2, true))));
    }
    let escape = MSG {
        hwnd: action,
        message: WM_KEYDOWN,
        wParam: WPARAM(VK_ESCAPE.0.into()),
        ..Default::default()
    };
    assert!(dialog.translate(&escape));
    assert!(matches!(next(), Some(Event::Review(2, false))));

    assert!(
        dialog
            .update(3, "WinPrompt", "partial\0hidden", Some("Confirm"))
            .is_err()
    );
    // SAFETY: The update failed closed on the same hidden control.
    assert!(!unsafe { IsWindowEnabled(action) }.as_bool());
    drop(dialog);
    // SAFETY: This tests the destroyed handle value without dereferencing it.
    assert!(!unsafe { IsWindow(Some(handle)) }.as_bool());
    Ok(())
}

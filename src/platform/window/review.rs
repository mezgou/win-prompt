//! Modeless, system-drawn fallback. The host still processes lock, shutdown and worker events.

use std::panic::catch_unwind;

use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, IsWindowEnabled, SetFocus,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, CreateDialogParamW, DestroyWindow, GWLP_USERDATA, GetDlgItem, GetWindowLongPtrW,
    GetWindowTextW, IDCANCEL, IsDialogMessageW, MSG, SW_SHOW, SetWindowLongPtrW, SetWindowTextW,
    ShowWindow, WM_CLOSE, WM_COMMAND, WM_INITDIALOG,
};
use windows::core::{HSTRING, PCWSTR, Result};

use super::{Event, Host, fail, post};

const TEMPLATE: PCWSTR = PCWSTR(std::ptr::without_provenance(2));
const BODY: i32 = 100;
const ACTION: i32 = 101;

pub(super) struct Dialog(HWND);

impl Host {
    pub(crate) fn review(
        &mut self,
        revision: usize,
        title: &str,
        body: &str,
        action: Option<&str>,
    ) -> Result<()> {
        let opening = self.review.is_none();
        let dialog = match &self.review {
            Some(dialog) => dialog,
            None => self.review.insert(Dialog::new(Some(self.hwnd()))?),
        };
        dialog.update(revision, title, body, action)?;
        if opening {
            // SAFETY: Only a user-requested, fully populated dialog is shown.
            let _ = unsafe { ShowWindow(dialog.0, SW_SHOW) };
        }
        Ok(())
    }

    pub(crate) fn dismiss_review(&mut self) {
        self.review = None;
    }
}

impl Dialog {
    fn new(owner: Option<HWND>) -> Result<Self> {
        // SAFETY: Resource 2 contains a hidden modeless dialog. The callback has static
        // lifetime and stores only an integer. The owner outlives this STA-bound window.
        let hwnd = unsafe {
            CreateDialogParamW(
                Some(GetModuleHandleW(None)?.into()),
                TEMPLATE,
                owner,
                Some(callback),
                LPARAM(0),
            )?
        };
        Ok(Self(hwnd))
    }

    fn update(&self, revision: usize, title: &str, body: &str, action: Option<&str>) -> Result<()> {
        let text = HSTRING::from(body);
        let mut copy = vec![0; text.len() + 1];

        // SAFETY: The dialog and its children belong to this UI thread. The setters
        // copy UTF-16 synchronously. Read back the entire disclosure before enabling
        // a decision so truncation or an embedded terminator cannot hide a path.
        unsafe {
            let button = GetDlgItem(Some(self.0), ACTION)?;
            let details = GetDlgItem(Some(self.0), BODY)?;
            SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
            if GetFocus() == button {
                let _ = SetFocus(Some(GetDlgItem(Some(self.0), IDCANCEL.0)?));
            }
            let _ = EnableWindow(button, false);
            SetWindowTextW(self.0, &HSTRING::from(title))?;
            SetWindowTextW(details, &text)?;
            let count = GetWindowTextW(details, &mut copy);
            if count <= 0 || copy[..count as usize] != *text {
                return Err(E_FAIL.into());
            }

            SetWindowTextW(button, &HSTRING::from(action.unwrap_or("Continue")))?;
            SetWindowLongPtrW(self.0, GWLP_USERDATA, revision as isize);
            if revision == 0 || GetWindowLongPtrW(self.0, GWLP_USERDATA) as usize != revision {
                return Err(E_FAIL.into());
            }
            let _ = EnableWindow(button, action.is_some());
        }
        Ok(())
    }

    pub(super) fn translate(&self, message: &MSG) -> bool {
        // SAFETY: The host provides its current message. Dialog navigation dispatches
        // handled messages synchronously and never borrows the application state.
        unsafe { IsDialogMessageW(self.0, message).as_bool() }
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        // SAFETY: A modeless dialog is destroyed exactly once on its owner thread.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

extern "system" fn callback(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> isize {
    catch_unwind(|| {
        let accepted = match message {
            WM_INITDIALOG => return 1, // The first tab stop in the template is Cancel.
            WM_CLOSE => false,
            WM_COMMAND if (wp.0 >> 16) as u32 == BN_CLICKED => match wp.0 as i32 {
                id if id == IDCANCEL.0 => false,
                ACTION => {
                    // SAFETY: The callback's own enabled child must be the sender.
                    // lParam is compared as a number and is never dereferenced.
                    let clicked = unsafe {
                        GetDlgItem(Some(hwnd), ACTION).is_ok_and(|button| {
                            button.0 as isize == lp.0 && IsWindowEnabled(button).as_bool()
                        })
                    };
                    if !clicked {
                        return 1;
                    }
                    true
                }
                _ => return 0,
            },
            _ => return 0,
        };

        // SAFETY: This dialog slot holds a revision number, never a pointer.
        let revision = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as usize;
        if revision != 0 {
            post(Event::Review(revision, accepted));
        }
        1
    })
    .unwrap_or_else(|error| fail(error).0)
}

#[cfg(test)]
mod tests;

use std::mem::DropGuard;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{LIM_SMALL, LoadIconMetric};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, MF_STRING, PostMessageW,
    SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};
use windows::core::{Result, w};

use super::window::{ICON, TRAY};

pub(super) struct Tray {
    data: NOTIFYICONDATAW,
}

impl Tray {
    pub(super) fn new(hwnd: HWND) -> Result<Self> {
        // SAFETY: The integer ID names the embedded icon in this executable.
        // LoadIconMetric transfers the resulting current-size icon to Tray.
        let icon =
            unsafe { LoadIconMetric(Some(GetModuleHandleW(None)?.into()), ICON, LIM_SMALL)? };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: TRAY,
            hIcon: icon,
            ..Default::default()
        };
        let title = concat!("WinPrompt ", env!("CARGO_PKG_VERSION"));
        for (unit, slot) in title.encode_utf16().zip(&mut data.szTip[..127]) {
            *slot = unit;
        }

        Ok(Self { data })
    }

    pub(super) fn add(&mut self) -> bool {
        self.data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: Explorer copies the structure. Its HWND and icon stay valid
        // until removal, and the callback version is negotiated on every add.
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &self.data).as_bool()
                && Shell_NotifyIconW(NIM_SETVERSION, &self.data).as_bool()
        }
    }

    pub(super) fn choose_exit(&self, mut point: POINT) -> Result<bool> {
        let hwnd = self.data.hWnd;

        // SAFETY: The owned menu and host stay live through the modal loop,
        // which may reenter the callback. No callback borrows Tray or the menu.
        unsafe {
            if point.x == -1 && point.y == -1 {
                GetCursorPos(&mut point)?;
            }
            let menu = DropGuard::new(CreatePopupMenu()?, |menu| {
                let _ = DestroyMenu(menu);
            });
            AppendMenuW(*menu, MF_STRING, 1, w!("Exit WinPrompt"))?;

            let _ = SetForegroundWindow(hwnd);
            let choice = TrackPopupMenu(
                *menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD,
                point.x,
                point.y,
                None,
                hwnd,
                None,
            );
            // Dismiss correctly on the next invocation after an outside click.
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            Ok(choice.0 == 1)
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: The tray is dropped before its host. The icon is ours to release.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
            let _ = DestroyIcon(self.data.hIcon);
        }
    }
}

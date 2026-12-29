use std::mem::DropGuard;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{LIM_SMALL, LoadIconMetric};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, MF_CHECKED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, PostMessageW, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, WM_NULL,
};
use windows::core::{HSTRING, PCWSTR, Result};

use super::window::{ICON, TRAY};
use crate::app::Command;

pub(crate) struct Tray {
    data: NOTIFYICONDATAW,
    pub(crate) registered: bool,
}

impl Tray {
    pub(crate) fn new(hwnd: HWND) -> Result<Self> {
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
        data.szTip = tooltip(concat!("WinPrompt ", env!("CARGO_PKG_VERSION")));

        Ok(Self {
            data,
            registered: false,
        })
    }

    pub(crate) fn add(&mut self) {
        self.data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: Explorer copies the structure. Its HWND and icon stay valid
        // until removal, and the callback version is negotiated on every add.
        self.registered = unsafe {
            (Shell_NotifyIconW(NIM_ADD, &self.data).as_bool()
                || Shell_NotifyIconW(NIM_MODIFY, &self.data).as_bool())
                && Shell_NotifyIconW(NIM_SETVERSION, &self.data).as_bool()
        };
    }

    pub(crate) fn update(&mut self, title: &str) {
        let tip = tooltip(title);
        if tip != self.data.szTip {
            self.data.szTip = tip;
            if !self.registered {
                return;
            }
            let info = NOTIFYICONDATAW {
                uFlags: NIF_TIP | NIF_SHOWTIP,
                ..self.data
            };
            // SAFETY: Shell reads the stack copy synchronously, including its UTF-16 buffer.
            self.registered = unsafe { Shell_NotifyIconW(NIM_MODIFY, &info).as_bool() };
        }
    }

    #[cfg(test)]
    pub(crate) fn current_tip(&self) -> String {
        let tip = self.data.szTip;
        let end = tip.iter().position(|&unit| unit == 0).unwrap();
        String::from_utf16(&tip[..end]).unwrap()
    }

    pub(crate) fn menu(&self, mut point: POINT, entries: &[MenuItem]) -> Result<Option<Command>> {
        let hwnd = self.data.hWnd;

        // SAFETY: The owned menu and host stay live through the modal loop,
        // which may reenter the callback. No callback borrows Tray or the menu.
        unsafe {
            if point.x == -1 && point.y == -1 {
                GetCursorPos(&mut point)?;
            }
            let popup = || {
                CreatePopupMenu().map(|menu| {
                    DropGuard::new(menu, |menu| {
                        let _ = DestroyMenu(menu);
                    })
                })
            };
            let menu = popup()?;
            let mut id = 0;
            for item in entries {
                let target = match item {
                    MenuItem::Separator => {
                        AppendMenuW(*menu, MF_SEPARATOR, 0, PCWSTR::null())?;
                        continue;
                    }
                    MenuItem::Action(_) => *menu,
                    MenuItem::Submenu(name, _) => {
                        let child = popup()?;
                        AppendMenuW(*menu, MF_POPUP, child.0 as usize, &HSTRING::from(*name))?;
                        // DestroyMenu on the parent now includes this submenu.
                        DropGuard::dismiss(child)
                    }
                };
                for &(_, name, checked) in item.actions() {
                    let flags = if checked {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    id += 1;
                    AppendMenuW(target, flags, id, &HSTRING::from(name))?;
                }
            }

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
            Ok(selection(entries, choice.0 as usize))
        }
    }
}

type Action = (Command, &'static str, bool);

pub(crate) enum MenuItem {
    Action(Action),
    Submenu(&'static str, Vec<Action>),
    Separator,
}

impl MenuItem {
    pub(crate) fn actions(&self) -> &[Action] {
        match self {
            Self::Action(entry) => std::slice::from_ref(entry),
            Self::Submenu(_, entries) => entries,
            Self::Separator => &[],
        }
    }
}

// TrackPopupMenu returns a single command ID across the entire menu tree.
fn selection(entries: &[MenuItem], id: usize) -> Option<Command> {
    let index = id.checked_sub(1)?;
    entries
        .iter()
        .flat_map(MenuItem::actions)
        .nth(index)
        .map(|a| a.0)
}

fn tooltip(title: &str) -> [u16; 128] {
    let mut buffer = [0; 128];
    let mut offset = 0;
    for ch in title.chars() {
        let end = offset + ch.len_utf16();
        if end >= buffer.len() {
            break;
        }
        ch.encode_utf16(&mut buffer[offset..end]);
        offset = end;
    }
    buffer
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::view::{Sample, View};
    use crate::app::{AnimationMode, AppState};

    #[test]
    fn popup_ids_skip_separators_and_submenu_headers() {
        use Command::{Animations, Exit, Open};

        let on = Animations(AnimationMode::On);
        let off = Animations(AnimationMode::Off);
        let menu = [
            MenuItem::Action((Open, "Open", false)),
            MenuItem::Separator,
            MenuItem::Submenu("Animations", vec![(on, "On", true), (off, "Off", false)]),
            MenuItem::Action((Exit, "Exit", false)),
        ];
        assert_eq!(selection(&menu, 0), None);
        for (index, command) in [Open, on, off, Exit].into_iter().enumerate() {
            assert_eq!(selection(&menu, index + 1), Some(command));
        }
        assert_eq!(selection(&menu, 5), None);
    }

    #[test]
    fn a_long_selection_cannot_displace_either_limit_or_its_reset() {
        let mut view = View::new(&AppState::new(Some(Sample::Partial), false));
        view.bucket = Some((1, "Project 🕓 ".repeat(14)));
        let full = view.description();
        assert!(full.encode_utf16().count() > 127);

        let summary = view.tray_summary();
        let payload = tooltip(&summary);
        let end = payload.iter().position(|&unit| unit == 0).unwrap();
        let tip = String::from_utf16(&payload[..end]).unwrap();
        assert_eq!(tip, summary);
        for fact in [
            "Limits #2",
            "5h",
            "74%",
            "2h 43m",
            "Week",
            "38%",
            "3d 12h",
            "Partial",
        ] {
            assert!(tip.contains(fact), "missing {fact} in {tip:?}");
        }
    }

    #[test]
    fn tip_is_terminated_and_never_splits_a_surrogate_pair() {
        let exact = format!("{}🕓", "x".repeat(125));
        let tip = tooltip(&exact);
        assert_eq!(String::from_utf16(&tip[..127]).unwrap(), exact);
        assert_eq!(tip[127], 0);

        let tip = tooltip(&format!("{}🕓", "x".repeat(126)));

        assert_eq!(tip[126], 0);
        assert!(String::from_utf16(&tip).is_ok());
    }
}

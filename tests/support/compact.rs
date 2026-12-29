//! Native input and tooltip lifetime on a private, never-switched desktop.

use std::mem::DropGuard;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{TOOLTIPS_CLASSW, WM_MOUSEHOVER, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus, SetFocus, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, FindWindowW, GW_OWNER, GetForegroundWindow, GetWindow,
    GetWindowRect, GetWindowTextW, IsWindowVisible, MA_NOACTIVATE, SendMessageW, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WS_EX_TOOLWINDOW, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use super::*;
use crate::account_fixture::{BINDING, begin, snapshot};
use crate::app::preferences::Operation;
use crate::app::{Page, Preferences};
use crate::domain::account::Credits;
use crate::domain::period::Period;
use crate::platform::accessibility::desktop;
use crate::platform::dispatcher::Dispatcher;
use crate::platform::session::Change;

fn input(ui: &mut Ui, message: u32) -> Result<()> {
    send(ui, message, 0)
}

fn send(ui: &mut Ui, message: u32, dx: i32) -> Result<()> {
    let bounds = ui.bounds;
    let x = (bounds.right - bounds.left) / 2 + dx;
    let y = (bounds.bottom - bounds.top) / 2;
    let key = if message == WM_KEYDOWN {
        VK_RETURN.0 as usize
    } else {
        0
    };
    // SAFETY: Synchronous synthetic input to this thread's own widget only.
    unsafe {
        SendMessageW(
            ui.host.widget(),
            message,
            Some(WPARAM(key)),
            Some(LPARAM(((y << 16) | x) as isize)),
        );
    }
    loop {
        let event = ui.host.next(None, Some(Duration::ZERO)).unwrap();
        // ReleaseCapture can synchronously queue WM_CAPTURECHANGED ahead of
        // the next input. Process it as the normal pump would.
        let capture_changed = matches!(event, window::Event::Cancel);
        assert!(!matches!(event, window::Event::Wake));
        assert_ne!(ui.handle(event), Effect::Exit);
        ui.present()?;
        if !capture_changed {
            return Ok(());
        }
    }
}

fn tooltip() -> Option<HWND> {
    // SAFETY: This desktop is exclusive to the fixture and the HWND is borrowed.
    unsafe { FindWindowW(TOOLTIPS_CLASSW, PCWSTR::null()).ok() }
}

fn hover(ui: &mut Ui) -> Result<HWND> {
    input(ui, WM_MOUSEMOVE)?;
    input(ui, WM_MOUSEHOVER)?;
    let hwnd = tooltip().expect("native Compact tooltip");
    let mut buffer = [0; 2048];
    let mut bounds = RECT::default();
    // SAFETY: Inspect the live common control on its owning thread.
    let len = unsafe {
        assert_eq!(GetWindow(hwnd, GW_OWNER)?, ui.host.widget());
        assert!(IsWindowVisible(hwnd).as_bool());
        GetWindowRect(hwnd, &mut bounds)?;
        GetWindowTextW(hwnd, &mut buffer)
    };
    let screen = ui.monitor.bounds;
    assert!(
        bounds.left >= screen.left
            && bounds.right <= screen.right
            && bounds.top >= screen.top
            && bounds.bottom <= screen.bottom,
        "tooltip {bounds:?} outside {screen:?}"
    );
    let text = String::from_utf16(&buffer[..len as usize]).unwrap();
    let view = ui.view.as_ref().unwrap();
    assert_eq!(text, view.description());
    assert_eq!(ui.tray.current_tip(), view.tray_summary());
    Ok(hwnd)
}

fn balance(ui: &mut Ui) -> Result<()> {
    ui.state = AppState::default();
    let prefs = Preferences {
        account: Some(BINDING),
        ..Default::default()
    };
    ui.dispatch(Event::Accepted(Operation::Read));
    ui.dispatch(Event::Completed(Outcome::Read(
        Ok(prefs),
        Registration::Absent,
    )));
    let request = begin(&mut ui.state);
    let mut data = snapshot("workspace");
    let bucket = &mut data.limits.as_mut().unwrap().buckets[0];
    bucket.name = Some(format!("Research & Development 🕓 {}", "x".repeat(256)));
    bucket.windows.clear();
    bucket.credits = Some(Credits {
        balance: Some("125.750".into()),
        ..Default::default()
    });
    ui.dispatch(Event::Observed(request, Ok(data).into()));
    ui.present()?;
    hover(ui)?;
    assert!(
        ui.tray
            .current_tip()
            .contains("Credits remaining · 125.750")
    );

    ui.dispatch(Event::Command(Command::Refresh));
    let request = begin(&mut ui.state);
    let mut failed = snapshot("workspace");
    failed.limits = Err(Failure::Service);
    ui.dispatch(Event::Observed(request, Ok(failed).into()));
    ui.present()?;
    assert!(tooltip().is_none());
    hover(ui)?;
    for text in [
        ui.tray.current_tip(),
        ui.view.as_ref().unwrap().description(),
    ] {
        assert!(text.contains("Stale") && text.contains("125.750"));
    }
    Ok(())
}

#[test]
#[ignore = "uses a private Windows desktop, native widget and common control"]
fn passive_hover_and_dismissal() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let mut ui = Ui::new(Some(Sample::Partial), false)?;
        ui.display.animations = false;
        ui.present()?;

        // SAFETY: A disposable sibling holds keyboard focus on the test STA.
        // No cursor movement or input is sent to the interactive desktop.
        let (editor, foreground) = unsafe {
            let editor = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Editor"),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )?;
            let editor = DropGuard::new(editor, |hwnd| {
                let _ = DestroyWindow(hwnd);
            });
            let _ = SetFocus(Some(*editor));
            assert_eq!(GetFocus(), *editor);
            assert_eq!(
                SendMessageW(ui.host.widget(), WM_MOUSEACTIVATE, None, None).0,
                MA_NOACTIVATE as isize
            );
            (editor, GetForegroundWindow())
        };
        let tip = hover(&mut ui)?;
        assert_eq!(hover(&mut ui)?, tip);
        assert_eq!(ui.state.presentation().form, Form::Compact);
        assert!(ui.state.focus.is_none());
        // SAFETY: Read the foreground and current test thread's focus only.
        unsafe {
            assert_eq!(GetForegroundWindow(), foreground);
            assert_eq!(GetActiveWindow(), *editor);
            assert_eq!(GetFocus(), *editor);
        }

        input(&mut ui, WM_MOUSELEAVE)?;
        input(&mut ui, WM_MOUSEHOVER)?;
        assert!(tooltip().is_none());
        hover(&mut ui)?;
        ui.dispatch(Event::Command(Command::Select(Period::SevenDays)));
        ui.present()?;
        input(&mut ui, WM_MOUSEHOVER)?;
        assert!(tooltip().is_none());

        // Moving past the threshold cancels the click even on a return to
        // the capsule. A pending hover must never show during capture.
        hover(&mut ui)?;
        input(&mut ui, WM_LBUTTONDOWN)?;
        send(&mut ui, WM_MOUSEMOVE, -64)?;
        assert!(ui.drag.as_ref().unwrap().destination.is_some());
        input(&mut ui, WM_MOUSEHOVER)?;
        assert!(tooltip().is_none());
        input(&mut ui, WM_LBUTTONUP)?;
        assert_eq!(ui.state.presentation().form, Form::Compact);

        hover(&mut ui)?;
        input(&mut ui, WM_LBUTTONDOWN)?;
        assert!(tooltip().is_none());
        input(&mut ui, WM_MOUSEHOVER)?;
        assert!(tooltip().is_none());
        input(&mut ui, WM_LBUTTONUP)?;
        assert_eq!(ui.state.focus, Some(Command::Account));
        input(&mut ui, WM_KEYDOWN)?;
        assert_eq!(ui.state.page, Page::Account);

        ui.dispatch(Event::Command(Command::Collapse));
        ui.present()?;
        balance(&mut ui)?;
        ui.dispatch(Event::Command(Command::TrayOnly));
        ui.present()?;
        assert!(tooltip().is_none());
        assert!(ui.tray.current_tip().contains("125.750"));
        ui.dispatch(Event::Command(Command::Hybrid));
        ui.present()?;
        hover(&mut ui)?;
        ui.handle(window::Event::Session(Change::Locked(true)));
        ui.present()?;
        input(&mut ui, WM_MOUSEHOVER)?;
        assert!(tooltip().is_none());
        assert!(ui.view.is_none());
        assert_eq!(ui.tray.current_tip(), "WinPrompt");
        Ok(())
    })
}

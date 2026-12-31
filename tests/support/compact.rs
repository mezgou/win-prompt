//! Native input and tooltip lifetime on a private, never-switched desktop.

use std::mem::DropGuard;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::Controls::{TOOLTIPS_CLASSW, WM_MOUSEHOVER, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus, SetFocus, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, FindWindowW, GW_OWNER, GetForegroundWindow, GetWindow,
    GetWindowRect, GetWindowTextW, IsWindowVisible, MA_NOACTIVATE, SendMessageW, WM_CANCELMODE,
    WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE, WindowFromPoint,
};
use windows::core::{PCWSTR, w};

use super::*;
use crate::account_fixture::{BINDING, begin, snapshot};
use crate::app::preferences::Operation;
use crate::app::presentation::Anchor;
use crate::app::{Page, Preferences};
use crate::domain::account::Credits;
use crate::domain::period::Period;
use crate::history_fixture::Fixture;
use crate::platform::accessibility::desktop;
use crate::platform::dispatcher::Dispatcher;
use crate::platform::session::Change;

fn input(ui: &mut Ui, message: u32) -> Result<()> {
    send(ui, message, 0)
}

fn center(bounds: RECT) -> POINT {
    POINT {
        x: bounds.left + (bounds.right - bounds.left) / 2,
        y: bounds.top + (bounds.bottom - bounds.top) / 2,
    }
}

fn send(ui: &mut Ui, message: u32, dx: i32) -> Result<()> {
    let mut point = center(ui.bounds);
    point.x += dx;
    send_at(ui, message, point)
}

fn queue_at(ui: &Ui, message: u32, x: i32, y: i32) {
    let key = match message {
        WM_KEYDOWN => VK_RETURN.0 as usize,
        WM_MOUSEMOVE if ui.drag.is_some() || ui.pressed.is_some() => MK_LBUTTON.0 as usize,
        _ => 0,
    };
    // SAFETY: Synchronous synthetic input to this thread's own widget only.
    unsafe {
        SendMessageW(
            ui.host.widget(),
            message,
            Some(WPARAM(key)),
            Some(LPARAM(((y << 16) | i32::from(x as u16)) as isize)),
        );
    }
}

fn send_at(ui: &mut Ui, message: u32, point: POINT) -> Result<()> {
    queue_at(
        ui,
        message,
        point.x - ui.bounds.left,
        point.y - ui.bounds.top,
    );
    deliver(ui, message)
}

fn deliver(ui: &mut Ui, message: u32) -> Result<()> {
    loop {
        let event = ui.host.next(None, Some(Duration::ZERO), None).unwrap();
        // Process earlier moves, DPI changes and capture loss in delivery order.
        let received = match event {
            window::Event::Pointer(Pointer::Down, _) => message == WM_LBUTTONDOWN,
            window::Event::Pointer(Pointer::Move { .. }, _) => message == WM_MOUSEMOVE,
            window::Event::Pointer(Pointer::Hover, _) => message == WM_MOUSEHOVER,
            window::Event::Pointer(Pointer::Up, _) => message == WM_LBUTTONUP,
            window::Event::Key(_) => message == WM_KEYDOWN,
            window::Event::Leave => message == WM_MOUSELEAVE,
            window::Event::Display => message == WM_DPICHANGED,
            window::Event::Wake => panic!("missing input {message:#x}"),
            _ => false,
        };
        assert_ne!(ui.handle(event), Effect::Exit);
        ui.present()?;
        if received {
            return Ok(());
        }
    }
}

#[test]
#[ignore = "uses a private Windows desktop and two adjacent displays"]
fn display_notification_keeps_the_captured_monitor() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let mut ui = Ui::new(Some(Sample::Partial), false)?;
        println!(
            "text={} animations={} contrast={}",
            ui.display.text, ui.display.animations, ui.display.contrast
        );
        ui.display.animations = false;
        ui.present()?;
        let primary = ui.monitor.clone();
        let area = primary.bounds;
        let POINT { x, y } = center(area);
        let other = [
            POINT {
                x: area.left - 1,
                y,
            },
            POINT { x: area.right, y },
            POINT { x, y: area.top - 1 },
            POINT { x, y: area.bottom },
        ]
        .into_iter()
        .filter_map(Monitor::at)
        .find(|screen| screen.bounds != area)
        .expect("a second display beside the midpoint of a primary edge");

        for (target, choice) in [
            (&other, WidgetScale::Percent100),
            (&primary, WidgetScale::Percent100),
            (&other, WidgetScale::Percent80),
            (&primary, WidgetScale::Percent120),
        ] {
            let saved = ui.state.prefs.anchor.clone();
            ui.dispatch(Event::Command(Command::Scale(choice)));
            ui.present()?;
            input(&mut ui, WM_LBUTTONDOWN)?;
            let point = center(target.work);
            send_at(&mut ui, WM_MOUSEMOVE, point)?;
            let preview = ui.bounds;
            assert_eq!(ui.monitor.bounds, target.bounds);

            // Exercise the real callback even if the physical displays share one DPI.
            let dpi = (target.scale() * 96.0) as usize;
            println!("dpi={dpi} widget={choice:?} work={:?}", target.work);
            let size = pixel_size(
                ui.layout.width,
                ui.layout.height,
                target.scale() * choice.factor(),
            );
            assert_eq!(
                (preview.right - preview.left, preview.bottom - preview.top),
                size
            );
            let mut actual = RECT::default();
            // SAFETY: The widget belongs to this private desktop. The suggested
            // rectangle stays live through the synchronous message only.
            unsafe {
                GetWindowRect(ui.host.widget(), &mut actual)?;
                assert_eq!(actual, preview);
                assert_eq!(WindowFromPoint(point), ui.host.widget());
                assert_ne!(
                    WindowFromPoint(POINT {
                        x: actual.left + 1,
                        y: actual.top + 1
                    }),
                    ui.host.widget()
                );
                SendMessageW(
                    ui.host.widget(),
                    WM_DPICHANGED,
                    Some(WPARAM(dpi | (dpi << 16))),
                    Some(LPARAM(&actual as *const RECT as isize)),
                );
            }
            deliver(&mut ui, WM_DPICHANGED)?;
            assert_eq!(ui.monitor.bounds, target.bounds);
            assert_eq!(ui.bounds, preview);
            assert_eq!(ui.state.prefs.anchor, saved);
            send_at(&mut ui, WM_LBUTTONUP, point)?;
            assert_eq!(ui.bounds, preview);
            let reopened = Monitor::resolve(&ui.state.prefs.anchor).unwrap();
            assert_eq!(reopened.bounds, target.bounds);
            assert_eq!(ui.state.presentation().form, Form::Compact);
        }

        // Simulate suppression discovered only at release, without a live
        // session change. The saved position must survive the cancelled drop.
        let saved = ui.state.prefs.anchor.clone();
        input(&mut ui, WM_LBUTTONDOWN)?;
        ui.session.change(Change::Locked(true));
        send_at(&mut ui, WM_LBUTTONUP, center(other.work))?;
        assert_eq!(ui.state.presentation().form, Form::Hidden);
        assert_eq!(ui.monitor, primary);
        assert_eq!(ui.state.prefs.anchor, saved);
        Ok(())
    })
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

fn open_saved(directory: &Directory) -> Result<(Ui, Workers)> {
    let mut ui = Ui::new(None, false)?;
    ui.display.animations = false;
    let mut workers = Workers::isolated(directory);
    settings::pump(&mut ui, &mut workers, |ui| ui.state.settled())?;
    Ok((ui, workers))
}

#[test]
#[ignore = "uses a private Windows desktop, mouse capture and disposable settings"]
fn drag_release_and_capture_loss() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let folder = Fixture::new();
        let directory = settings::private_directory(&folder);
        let missing = Preferences {
            anchor: Anchor {
                monitor: r"\\.\DISPLAY99999999".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let bytes = crate::storage::settings::encode(&missing).unwrap();
        directory.write_settings(&bytes).unwrap();
        let (mut ui, mut workers) = open_saved(&directory)?;
        assert_eq!(ui.monitor, Monitor::resolve(&Anchor::default()).unwrap());

        // Opening both forms on the fallback must leave the missing device saved.
        for command in [Command::Open, Command::Collapse] {
            ui.dispatch(Event::Command(command));
            ui.present()?;
            let work = ui.monitor.work;
            assert!(ui.bounds.left >= work.left && ui.bounds.right <= work.right);
            assert!(ui.bounds.top >= work.top && ui.bounds.bottom <= work.bottom);
        }
        assert_eq!(ui.state.prefs, missing);
        let start = ui.bounds;

        // The release can be the first message past the threshold, still inside Compact.
        input(&mut ui, WM_LBUTTONDOWN)?;
        assert!(ui.state.pending().is_none());
        send(&mut ui, WM_LBUTTONUP, -64)?;
        assert_eq!(ui.state.presentation().form, Form::Compact);
        assert!((ui.bounds.left - (start.left - 64)).abs() <= 1);
        let Some(Operation::Save(saved)) = ui.state.pending() else {
            panic!("missing placement write");
        };
        assert_ne!(saved.anchor.monitor, missing.anchor.monitor);
        let placed = ui.bounds;
        settings::pump(&mut ui, &mut workers, |ui| ui.state.settled())?;
        let stamp = directory.settings().unwrap().stamp;
        settings::shutdown(&mut ui, &mut workers);
        drop(ui);

        let (mut ui, mut workers) = open_saved(&directory)?;
        assert_eq!(ui.state.prefs, *saved);
        assert_eq!(ui.bounds, placed);

        // Two pressed moves can arrive before the first one is dispatched.
        // Returning to the original screen point consumes the click.
        input(&mut ui, WM_LBUTTONDOWN)?;
        let x = (placed.right - placed.left) / 2;
        let y = (placed.bottom - placed.top) / 2;
        queue_at(&ui, WM_MOUSEMOVE, x - 64, y);
        queue_at(&ui, WM_MOUSEMOVE, x, y);
        input(&mut ui, WM_LBUTTONUP)?;
        assert_eq!(ui.bounds, placed);
        assert!(ui.state.pending().is_none());
        assert_eq!(ui.state.presentation().form, Form::Compact);

        // A late up must not commit a preview after cancellation. ReleaseCapture
        // queues WM_CAPTURECHANGED, including when cancellation already ran.
        for cancel in [
            |ui: &mut Ui| ui.host.capture(false),
            |ui: &mut Ui| queue_at(ui, WM_CANCELMODE, 0, 0),
            |ui: &mut Ui| {
                ui.handle(window::Event::Key(Key::Escape));
            },
            |ui: &mut Ui| {
                ui.set_drag_monitor(None);
            },
        ] {
            input(&mut ui, WM_LBUTTONDOWN)?;
            send(&mut ui, WM_MOUSEMOVE, -64)?;
            assert_ne!(ui.bounds, placed);
            assert!(ui.state.pending().is_none());
            cancel(&mut ui);
            input(&mut ui, WM_LBUTTONUP)?;
            assert_eq!(ui.bounds, placed);
            assert_eq!(ui.state.prefs, *saved);
            assert!(ui.state.pending().is_none());
            assert_eq!(ui.state.presentation().form, Form::Compact);
        }

        assert!(directory.check_settings(stamp).is_ok());
        ui.dispatch(Event::Command(Command::Lock));
        input(&mut ui, WM_LBUTTONDOWN)?;
        send(&mut ui, WM_MOUSEMOVE, -64)?;
        assert_eq!(ui.bounds, placed);
        send(&mut ui, WM_LBUTTONUP, -64)?;
        assert_eq!(ui.state.presentation().form, Form::Expanded);
        assert_eq!(ui.state.prefs.anchor, saved.anchor);
        settings::pump(&mut ui, &mut workers, |ui| ui.state.settled())?;
        settings::shutdown(&mut ui, &mut workers);
        Ok(())
    })
}

#[test]
#[ignore = "uses a private Windows desktop, native widget and mouse capture"]
fn summary_background_requires_a_completed_click() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let mut ui = Ui::new(Some(Sample::Weekly), false)?;
        ui.display.animations = false;
        ui.dispatch(Event::Command(Command::Open));
        ui.present()?;

        let click = |ui: &mut Ui, point| -> Result<()> {
            send_at(ui, WM_LBUTTONDOWN, point)?;
            send_at(ui, WM_LBUTTONUP, point)
        };
        let origin = (ui.bounds.left, ui.bounds.top);
        let target = |command| {
            let item = ui
                .layout
                .targets
                .iter()
                .find(|t| t.command == command)
                .unwrap();
            ui.layout
                .visible(item.bounds)
                .unwrap()
                .pixels(ui.scale(), origin)
        };
        let meter = center(target(None));
        let account = center(target(Some(Command::Account)));
        let arrow = target(Some(Command::Collapse));
        let handle = center(ui.layout.drag.pixels(ui.scale(), origin));
        let edge = POINT {
            x: ui.bounds.left,
            y: meter.y,
        };

        // Moving and returning, capture loss and a release one pixel outside
        // the widget must all consume the press without triggering Collapse.
        send_at(&mut ui, WM_LBUTTONDOWN, meter)?;
        assert!(ui.pressed_button().is_none());
        send_at(
            &mut ui,
            WM_MOUSEMOVE,
            POINT {
                x: meter.x - 64,
                ..meter
            },
        )?;
        send_at(&mut ui, WM_LBUTTONUP, meter)?;
        assert_eq!(ui.state.presentation().form, Form::Expanded);
        send_at(&mut ui, WM_LBUTTONDOWN, meter)?;
        ui.host.capture(false);
        send_at(&mut ui, WM_LBUTTONUP, meter)?;
        assert_eq!(ui.state.presentation().form, Form::Expanded);
        send_at(&mut ui, WM_LBUTTONDOWN, edge)?;
        send_at(
            &mut ui,
            WM_LBUTTONUP,
            POINT {
                x: edge.x - 1,
                ..edge
            },
        )?;
        assert_eq!(ui.state.presentation().form, Form::Expanded);

        // The drag handle also accepts a click. Once locked it must still
        // distinguish the arrow from the adjacent background.
        click(&mut ui, handle)?;
        assert_eq!(ui.state.presentation().form, Form::Compact);
        ui.dispatch(Event::Command(Command::Lock));
        ui.dispatch(Event::Command(Command::Open));
        ui.present()?;
        let inside = POINT {
            x: arrow.left,
            ..center(arrow)
        };
        let adjacent = POINT {
            x: arrow.left - 1,
            ..inside
        };
        for (down, up) in [(inside, adjacent), (adjacent, inside)] {
            send_at(&mut ui, WM_LBUTTONDOWN, down)?;
            send_at(&mut ui, WM_LBUTTONUP, up)?;
            assert_eq!(ui.state.presentation().form, Form::Expanded);
        }

        click(&mut ui, account)?;
        assert_eq!(ui.state.page, Page::Account);
        let detail = POINT {
            x: ui.bounds.left + 4,
            ..center(ui.bounds)
        };
        click(&mut ui, detail)?;
        assert_eq!(ui.state.page, Page::Account);
        ui.dispatch(Event::Command(Command::Back));
        ui.present()?;
        click(&mut ui, meter)?;
        assert_eq!(ui.state.presentation().form, Form::Compact);

        ui.dispatch(Event::Command(Command::TrayOnly));
        ui.dispatch(Event::Command(Command::Open));
        ui.present()?;
        click(&mut ui, edge)?;
        assert_eq!(ui.state.presentation().form, Form::Hidden);
        Ok(())
    })
}

#[test]
#[ignore = "uses a private Windows desktop, native widget and disposable settings"]
fn widget_scale_resizes_details_and_survives_restart() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let folder = Fixture::new();
        let directory = settings::private_directory(&folder);
        let (mut ui, mut workers) = open_saved(&directory)?;
        let original = ui.bounds;
        let anchor = ui.state.prefs.anchor.clone();
        let resize = |ui: &mut Ui, choice: WidgetScale| -> Result<()> {
            ui.dispatch(Event::Command(Command::Scale(choice)));
            ui.present()?;
            assert_eq!(ui.state.prefs.anchor, anchor);
            assert_eq!(
                (ui.bounds.right, ui.bounds.bottom),
                (original.right, original.bottom)
            );
            Ok(())
        };

        resize(&mut ui, WidgetScale::Percent80)?;
        assert!(ui.bounds.left > original.left);
        input(&mut ui, WM_LBUTTONDOWN)?;
        input(&mut ui, WM_LBUTTONUP)?;
        assert_eq!(ui.state.presentation().form, Form::Expanded);
        input(&mut ui, WM_KEYDOWN)?;
        assert_eq!(ui.state.page, Page::Account);

        // The live provider and pointer must move together, even though
        // neither the displayed facts nor the logical focus changed.
        for choice in [WidgetScale::Percent80, WidgetScale::Percent120] {
            resize(&mut ui, choice)?;
            let back = ui.host.access.assert_focus(6)?;
            // SAFETY: This test STA owns the widget and retains the live Back fragment.
            let b = unsafe { back.BoundingRectangle()? };
            let inset = (20.0 * ui.monitor.scale() * choice.factor()).round() as i32;
            assert_eq!(b.left as i32, ui.bounds.left + inset);
            let point = POINT {
                x: b.left as i32,
                y: (b.top + b.height / 2.0) as i32,
            };
            send_at(&mut ui, WM_MOUSEMOVE, point)?;
            assert_eq!(ui.hover, Some(Command::Back));
        }

        ui.handle(window::Event::Key(Key::Escape));
        ui.handle(window::Event::Key(Key::Escape));
        settings::pump(&mut ui, &mut workers, |ui| ui.state.settled())?;
        assert_eq!(ui.state.presentation().form, Form::Compact);
        let enlarged = ui.bounds;
        assert!(enlarged.left < original.left);
        settings::shutdown(&mut ui, &mut workers);
        drop(ui);

        let (mut ui, mut workers) = open_saved(&directory)?;
        assert_eq!(ui.state.prefs.widget_scale, WidgetScale::Percent120);
        assert_eq!(ui.bounds, enlarged);
        ui.drawing_error();
        resize(&mut ui, WidgetScale::Percent100)?;
        assert!(!ui.state.drawing_failed);
        assert_eq!(ui.bounds, original);
        settings::pump(&mut ui, &mut workers, |ui| ui.state.settled())?;
        settings::shutdown(&mut ui, &mut workers);
        Ok(())
    })
}

#[test]
#[ignore = "uses a private Windows desktop, native widget and UI Automation provider"]
fn keyboard_and_pointer_focus() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let mut ui = Ui::new(Some(Sample::Standard), false)?;
        ui.display.animations = false;
        ui.display.contrast = false;
        ui.display.always_show_focus = false;
        ui.present()?;

        input(&mut ui, WM_LBUTTONDOWN)?;
        input(&mut ui, WM_LBUTTONUP)?;
        input(&mut ui, WM_MOUSELEAVE)?;
        assert_eq!(ui.submitted_focus, None);
        let account = ui.host.access.assert_focus(2)?;

        // Even SetFocus on the current button must paint, with no layout change.
        // SAFETY: This live fragment belongs to the test widget on this STA.
        unsafe { account.SetFocus()? };
        loop {
            let event = ui.host.next(None, Some(Duration::ZERO), None).unwrap();
            let accepted = matches!(event, window::Event::Automation(_));
            assert!(!matches!(event, window::Event::Wake));
            assert_eq!(ui.handle(event), Effect::None);
            ui.present()?;
            if accepted {
                break;
            }
        }
        assert_eq!(ui.submitted_focus, Some(Command::Account));
        let header = POINT {
            x: ui.bounds.left + (36.0 * ui.scale()) as i32,
            y: ui.bounds.top + (36.0 * ui.scale()) as i32,
        };
        send_at(&mut ui, WM_MOUSEMOVE, header)?;
        input(&mut ui, WM_MOUSELEAVE)?;
        assert_eq!(ui.submitted_focus, Some(Command::Account));

        // Account and Back overlap here. The pointer must retire the cue
        // without dropping the new page's accessible focus or its opener.
        for id in [6, 2] {
            send_at(&mut ui, WM_LBUTTONDOWN, header)?;
            send_at(&mut ui, WM_LBUTTONUP, header)?;
            input(&mut ui, WM_MOUSELEAVE)?;
            ui.host.access.assert_focus(id)?;
            assert_eq!(ui.submitted_focus, None);
        }

        let mut key = |key, command, id| -> Result<()> {
            ui.handle(window::Event::Key(key));
            ui.present()?;
            assert_eq!(ui.submitted_focus, Some(command));
            ui.host.access.assert_focus(id)?;
            Ok(())
        };
        key(Key::Tab(true), Command::Collapse, 3)?;
        key(Key::Tab(false), Command::Account, 2)?;
        key(Key::Invoke, Command::Back, 6)?;
        key(Key::Escape, Command::Account, 2)?;
        key(Key::Tab(true), Command::Collapse, 3)?;
        key(Key::Tab(true), Command::Select(Period::Today), 10)?;
        key(Key::Arrow(true), Command::Select(Period::SevenDays), 11)?;
        assert_eq!(ui.state.prefs.period, Period::SevenDays);
        Ok(())
    })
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
        assert!(ui.drag.as_ref().unwrap().point.is_some());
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

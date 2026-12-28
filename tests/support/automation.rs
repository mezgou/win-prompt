//! Exercise the real reducer, DirectWrite layout, projection and provider through
//! an external UIA process. Both test threads use a private, never-switched desktop.

#[path = "automation/client.rs"]
mod client;
#[path = "automation/events.rs"]
mod events;

use std::io::Read;
use std::mem::DropGuard;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetWindowRect, IsWindowVisible, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SWP_NOACTIVATE,
    SWP_NOZORDER, SetWindowPos, WM_APP,
};
use windows::core::Result;

use super::{input, projection};
use crate::app::view::{Sample, View};
use crate::app::{AppState, Command as WidgetCommand, Event, Page};
use crate::domain::period::Period;
use crate::platform::accessibility::{Accessibility, Action, Role, desktop, with_test_window};
use crate::render::{Layout, Text};

const CHILD: &str = "WINPROMPT_UIA_TEST_TARGET";
const STATUS: &str = "Synthetic limit status";
const DETACH: u32 = WM_APP + 38;
const RESIZE: u32 = WM_APP + 39;
const LARGE_TEXT: u32 = WM_APP + 40;
const DISPLAY_PERCENT: [usize; 4] = [100, 125, 150, 200];

#[test]
fn shared_retry_has_one_identity_and_one_tab_stop() -> Result<()> {
    desktop::create(|_| {
        let mut state = AppState::new(Some(Sample::Standard), false);
        state.update(Event::Command(WidgetCommand::Open), &[]);
        let mut view = View::new(&state);
        view.limits.clear();
        view.usage = None;
        view.notice.title = "Limits unavailable".into();
        view.local.title = "History unavailable".into();
        let mut text = Text::new()?;

        for (command, id) in [
            (WidgetCommand::Refresh, 24),
            (WidgetCommand::RetryPreferences, 32),
            (WidgetCommand::ReloadPreferences, 35),
        ] {
            view.notice.action = Some((command, "Retry"));
            view.local.action = Some((command, "Retry"));
            view.focus = Some(command);
            let layout = Layout::measure(&view, &mut text)?;
            let tree = projection(&layout, &view, RECT::default(), 36, 1.0);

            assert_eq!(tree.items.iter().filter(|item| item.id == id).count(), 1);
            assert_eq!(tree.focus, Some(id));
            assert_eq!(layout.tabs.iter().filter(|tab| **tab == command).count(), 1);
            assert!(tree.items.iter().any(|item| item.name == view.notice.title));
            assert!(tree.items.iter().any(|item| item.name == view.local.title));
        }
        Ok(())
    })
}

#[test]
fn focused_footer_stays_visible_when_the_work_area_shrinks() -> Result<()> {
    desktop::create(|_| {
        let mut state = AppState::new(Some(Sample::Standard), false);
        state.update(Event::Command(WidgetCommand::Open), &[]);
        let mut view = View::new(&state);
        view.focus = Some(WidgetCommand::Cost);
        let mut text = Text::new()?;
        let mut offset = 0.0;

        for height in [480.0, 234.0, 188.0, 480.0] {
            let mut layout = Layout::measure(&view, &mut text)?;
            layout.fit(height, offset, view.focus);
            let tree = projection(&layout, &view, RECT::default(), 36, 1.0);
            let cost = tree.items.iter().find(|item| item.id == 5).unwrap();
            let footer = layout
                .targets
                .iter()
                .find(|t| t.command == view.focus)
                .unwrap();
            let visible = layout.visible(footer.bounds).unwrap();

            assert_eq!(tree.focus, Some(cost.id));
            assert_eq!(visible.h, footer.bounds.h);
            assert_eq!(cost.bounds.top, visible.y.round() as i32);
            assert_eq!(cost.bounds.bottom, (visible.y + visible.h).round() as i32);
            assert_eq!(
                layout
                    .hit((visible.x + 2.0, visible.y + 2.0))
                    .unwrap()
                    .command,
                view.focus
            );
            offset = layout.offset();
        }
        Ok(())
    })
}

#[test]
fn unknown_and_zero_limits_stay_distinct_without_announcing_reset_ticks() -> Result<()> {
    desktop::create(|_| {
        let mut state = AppState::new(Some(Sample::Partial), false);
        state.update(Event::Command(WidgetCommand::Open), &[]);
        let mut view = View::new(&state);
        // Exercise the real status projection using synthetic values only.
        view.sample = false;
        view.limits[0].remaining = None;
        view.limits[1].remaining = Some(0);
        let mut text = Text::new()?;

        for minutes in [31, 30, 29] {
            view.limits[1].reset = format!("Resets in {minutes}m");
            let layout = Layout::measure(&view, &mut text)?;
            let tree = projection(&layout, &view, RECT::default(), 36, 1.0);

            assert_eq!(
                tree.status.as_deref(),
                Some("Limits available. Partial estimate")
            );
            assert!(matches!(tree.items[2].role, Role::Text));
            assert!(tree.items[2].name.contains("unavailable"));
            assert!(matches!(tree.items[3].role, Role::Range(0)));
            assert!(tree.items[3].name.contains(&view.limits[1].reset));
            assert_eq!((tree.items[2].id, tree.items[3].id), (100_002, 100_003));
        }
        Ok(())
    })
}

#[test]
#[ignore = "spawns an isolated synthetic UIA client on a private Windows desktop"]
fn external_client_operates_the_widget() -> Result<()> {
    if let Ok(value) = std::env::var(CHILD) {
        let (name, target) = value.split_once(':').expect("synthetic target");
        let (pid, hwnd) = target
            .split_once(':')
            .expect("synthetic widget PID and HWND");
        let pid: u32 = pid.parse().unwrap();
        let address: usize = hwnd.parse().unwrap();
        return desktop::join(name, move || client::inspect(pid, HWND(address as _)));
    }

    desktop::create(|name| {
        with_test_window(|hwnd, accessibility, message| serve(hwnd, accessibility, message, &name))
    })
}

fn serve(hwnd: HWND, accessibility: &Accessibility, message: u32, name: &str) -> Result<()> {
    let mut state = AppState::new(Some(Sample::Standard), false);
    let mut text = Text::new()?;
    let mut layout = Layout::measure(&View::new(&state), &mut text)?;
    let mut small = false;
    let mut display = None;
    publish(hwnd, accessibility, &state, &layout, display)?;

    let test = concat!(module_path!(), "::external_client_operates_the_widget");
    let (_, test) = test.split_once("::").unwrap();
    let target = format!("{name}:{}:{}", std::process::id(), hwnd.0 as usize);
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            test,
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, target)
        .env("RUST_BACKTRACE", "0")
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child = DropGuard::new(child, |mut client| {
        if let Ok(None) = client.try_wait() {
            let _ = client.kill();
            let _ = client.wait();
        }
    });

    let mut calls = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < deadline, "external client timed out");
        if let Some(status) = child.try_wait().unwrap() {
            if !status.success() {
                let mut error = String::new();
                child
                    .stderr
                    .take()
                    .unwrap()
                    .take(4096)
                    .read_to_string(&mut error)
                    .unwrap();
                panic!("external UIA client exited with {status} after {calls:?}\n{error}");
            }
            break;
        }

        let mut msg = MSG::default();
        // SAFETY: Pump only this test STA. All callbacks belong to the hidden
        // fixture or its COM apartment. No user input is sent.
        if !unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: No handles are supplied. Wait briefly for this STA's messages.
            unsafe { MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
            continue;
        }
        if msg.hwnd == hwnd && msg.message == DETACH {
            // Disconnect outside the callback while the client still holds its references.
            accessibility.disconnect();
            continue;
        }
        if msg.hwnd == hwnd && matches!(msg.message, RESIZE | LARGE_TEXT) {
            if msg.message == LARGE_TEXT {
                assert!(DISPLAY_PERCENT.contains(&msg.wParam.0));
                display = Some(msg.wParam.0 as f32 / 100.0);
            } else {
                small = !small;
            }
            layout = measure(&state, &mut text, small, display.is_some())?;
            publish(hwnd, accessibility, &state, &layout, display)?;
            continue;
        }
        if msg.hwnd != hwnd || msg.message != message {
            // SAFETY: Windows filled this message for our test thread.
            unsafe { DispatchMessageW(&msg) };
            continue;
        }

        let request = accessibility
            .ticket(msg.wParam, msg.lParam)
            .and_then(|ticket| accessibility.action(ticket));
        if let Some(action) = request {
            calls.push(action);
            // Project the real reducer. Never execute activation, tray or worker effects.
            if let Some(amount) = action.scroll_delta(layout.offset()) {
                assert!(layout.scroll(amount));
            } else {
                let event = input(&layout, action).expect("mapped synthetic control");
                state.update(event, &layout.tabs);
                small |= action == Action::Invoke(3);
                layout = measure(&state, &mut text, small, display.is_some())?;
            }
            publish(hwnd, accessibility, &state, &layout, display)?;
        }
    }

    use Action::{Focus, Invoke, ScrollBy, ScrollTo};
    let mut expected = vec![
        Invoke(1),
        Invoke(11),
        Focus(5),
        Invoke(5),
        Focus(33),
        Invoke(6),
        Invoke(4),
        Invoke(6),
        Invoke(2),
        Invoke(6),
        Invoke(3),
        Invoke(1),
        ScrollBy(32.0),
        ScrollTo(166.0),
        ScrollTo(0.0),
        ScrollTo(162.0),
    ];
    for _ in DISPLAY_PERCENT {
        expected.extend([Focus(11), Focus(5), Focus(2)]);
    }
    assert_eq!(calls, expected);
    Ok(())
}

fn measure(state: &AppState, text: &mut Text, small: bool, large: bool) -> Result<Layout> {
    let view = View::new(state);
    let mut layout = if large {
        Layout::measure_in(&view, text, (320.0, 234.0), 2.0, false)?
    } else {
        Layout::measure(&view, text)?
    };
    if small || large {
        layout.fit(234.0, 0.0, view.focus);
    }
    Ok(layout)
}

fn publish(
    hwnd: HWND,
    accessibility: &Accessibility,
    state: &AppState,
    layout: &Layout,
    display: Option<f32>,
) -> Result<()> {
    let view = View::new(state);
    // Simulate display scales and a negative monitor origin. No
    // display changes or queries of the user's monitor layout are needed.
    let (scale, left, top) = if layout.scrollable() {
        (display.unwrap_or(2.0), -860, -560)
    } else if view.page != Page::Summary {
        (1.0, 80, 40)
    } else {
        (1.5, 180, 140)
    };
    let width = (layout.width * scale).round() as i32;
    let height = (layout.height * scale).round() as i32;
    let bounds = RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };

    // SAFETY: This thread owns the hidden HWND. Resize without showing,
    // reordering or activating it. The private desktop is never made visible.
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            bounds.left,
            bounds.top,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )?;
        let mut actual = RECT::default();
        GetWindowRect(hwnd, &mut actual)?;
        assert_eq!(actual, bounds);
        assert!(!IsWindowVisible(hwnd).as_bool());
    }

    let radius = (layout.radius * scale).round() as i32;
    let mut tree = projection(layout, &view, bounds, radius, scale);
    // Keep the synthetic status unchanged through all later redraws and pages
    // to check that UIA clients receive just one notification.
    if view.period == Period::SevenDays {
        tree.status = Some(STATUS.into());
    }
    accessibility.update(tree);
    Ok(())
}

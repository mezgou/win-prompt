use std::mem::DropGuard;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_POPUP,
};
use windows_core::w;

use super::{Context, Observation, Window, covers, covers_monitor};

fn application(address: isize) -> Window {
    Window {
        address,
        process: 19,
        thread: 82,
    }
}

pub(super) fn hidden_window() -> impl std::ops::Deref<Target = HWND> {
    // SAFETY: STATIC is a built-in window class. The HWND belongs to this test
    // thread, has no external data, and is never shown or activated.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("Synthetic host"),
            WS_POPUP,
            0,
            0,
            376,
            400,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();

    DropGuard::new(hwnd, |hwnd| {
        // SAFETY: The guard is local to the creating thread and owns this test window.
        let _ = unsafe { DestroyWindow(hwnd) };
    })
}

#[test]
fn transient_gaps_hold_context_and_only_external_switches_end_a_visit() {
    let mut context = Context::default();
    let desktop = application(1);
    let editor = application(2);

    assert_eq!(context.unchanged(false), Observation::default());
    let first = context.external(desktop, true, false, false);
    assert!(first.desktop);
    assert!(!first.external_change);
    assert_eq!(context.unchanged(false), first);

    let switch = context.external(editor, false, false, false);
    assert!(switch.external_change);
    assert!(!switch.desktop);
    let resize = context.external(editor, false, true, false);
    assert!(resize.fullscreen);
    assert!(!resize.external_change);

    context.own = true;
    let overlay = context.unchanged(true);
    assert!(overlay.presenting && overlay.fullscreen);
    assert!(!overlay.external_change);

    let returned = context.external(editor, false, false, false);
    assert!(returned.external_change);
    assert_eq!(
        context.external(editor, false, false, false),
        Observation::default()
    );
}

#[test]
fn fullscreen_requires_the_entire_widget_display_including_the_taskbar() {
    let display = RECT {
        left: -1920,
        top: -120,
        right: 0,
        bottom: 960,
    };
    let work_area = RECT {
        bottom: 912,
        ..display
    };
    let adjacent = RECT {
        left: 0,
        right: 1920,
        ..display
    };
    let spanning = RECT {
        right: 1920,
        ..display
    };

    assert!(covers(&display, &display));
    assert!(covers(&spanning, &display));
    assert!(!covers(&work_area, &display));
    assert!(!covers(&adjacent, &display));
    assert!(!covers(&display, &RECT::default()));
}

#[test]
fn hidden_frame_never_counts_as_fullscreen_even_with_an_exclusive_hint() {
    let host = hidden_window();
    let display = RECT {
        left: 0,
        top: 0,
        right: 376,
        bottom: 400,
    };

    assert!(!covers_monitor(*host, &display, false));
    assert!(!covers_monitor(*host, &display, true));
    assert!(Window::identify(HWND::default()).is_none());
}

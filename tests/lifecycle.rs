//! Run explicitly on a Windows desktop with Explorer.

use std::mem::DropGuard;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, WM_APP, WM_CLOSE, WM_KEYDOWN, WindowFromPoint,
};
use windows::core::{PCWSTR, w};

fn find(pid: u32, class: PCWSTR) -> Option<HWND> {
    let mut previous = None;

    // SAFETY: class is a static window class. This read-only enumeration
    // returns only windows owned by our still-running test process.
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, previous, class, None) {
            let mut owner = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            if owner == pid {
                return Some(hwnd);
            }
            previous = Some(hwnd);
        }
    }
    None
}

#[test]
#[ignore = "requires an interactive Windows 11 session with Explorer"]
fn registers_and_removes_a_real_tray_icon() {
    check_tray(Command::new(env!("CARGO_BIN_EXE_win-prompt")));
}

#[test]
#[ignore = "requires Explorer and a verified package per docs/verification/portable.md"]
fn staged_package_tray_lifecycle() {
    let package = PathBuf::from(
        std::env::var_os("WINPROMPT_TEST_PACKAGE").expect("specify a trusted package directory"),
    );
    assert!(package.is_absolute());
    // A package must find its resources without the checkout as its working directory.
    let mut command = Command::new(package.join("win-prompt.exe"));
    command.current_dir(package);
    check_tray(command);
}

fn check_tray(mut command: Command) {
    // SAFETY: This test thread needs physical coordinates. Restore its original
    // DPI context after the child exits, including on early failures.
    let _dpi = unsafe {
        let prior = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        DropGuard::new(prior, |context| {
            SetThreadDpiAwarenessContext(context);
        })
    };
    // SAFETY: A borrowed window identity used only for equality.
    let initial = unsafe { GetForegroundWindow() };
    let start = Instant::now();
    let process = command.arg("--sample").spawn().unwrap();
    let mut process = DropGuard::new(process, |mut child| {
        let _ = child.kill();
        let _ = child.wait();
    });

    let icon = loop {
        assert!(start.elapsed() < Duration::from_secs(10), "missing tray");
        assert!(process.try_wait().unwrap().is_none());
        if let Some(hwnd) = find(process.id(), w!("WinPrompt.Host")) {
            let icon = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: hwnd,
                uID: 1,
                ..Default::default()
            };
            // SAFETY: Explorer reads a complete, stack-owned icon identifier.
            if unsafe { Shell_NotifyIconGetRect(&icon) }.is_ok() {
                break icon;
            }
        }
        thread::sleep(Duration::from_millis(5));
    };
    println!("Tray reported by Explorer after {:?}", start.elapsed());

    let widget = find(process.id(), w!("WinPrompt.Widget")).unwrap();
    let resting = wait_for(widget, |_| true);
    // SAFETY: Comparing borrowed handles without interacting with the foreground.
    let passive = unsafe { GetForegroundWindow() };
    assert_ne!(passive, widget);
    assert_eq!(initial, passive, "foreground changed during passive launch");
    check_region(widget, resting);

    // SAFETY: Send the test process its payload-free keyboard tray callback.
    unsafe {
        PostMessageW(
            Some(icon.hWnd),
            WM_APP + 1,
            WPARAM(0),
            LPARAM((1 << 16) | 1025),
        )
    }
    .unwrap();
    let expanded = wait_for(widget, |rect| {
        rect.bottom - rect.top > rect.right - rect.left
    });
    assert_eq!(
        (resting.right, resting.bottom),
        (expanded.right, expanded.bottom)
    );
    check_region(widget, expanded);

    // SAFETY: Escape here addresses only the sample, never the active editor.
    unsafe { PostMessageW(Some(widget), WM_KEYDOWN, WPARAM(27), LPARAM(0)) }.unwrap();
    let compact = wait_for(widget, |rect| {
        rect.bottom - rect.top < (rect.right - rect.left) / 2
    });
    assert_eq!(
        (compact.right, compact.bottom),
        (expanded.right, expanded.bottom)
    );
    check_region(widget, compact);

    // SAFETY: WM_CLOSE carries no pointers and targets only our test host.
    unsafe { PostMessageW(Some(icon.hWnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
    let start = Instant::now();
    while process.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(5), "did not exit");
        thread::sleep(Duration::from_millis(10));
    }
    let status = process.wait().unwrap();
    assert!(status.success(), "sample failed on exit: {status}");

    // SAFETY: The shell looks up the old handle value without dereferencing it.
    assert!(unsafe { Shell_NotifyIconGetRect(&icon) }.is_err());
}

fn wait_for(widget: HWND, ready: impl Fn(RECT) -> bool) -> RECT {
    let start = Instant::now();
    loop {
        let mut rect = RECT::default();
        // SAFETY: The widget is owned by our child. GetWindowRect writes one RECT.
        let visible = unsafe {
            GetWindowRect(widget, &mut rect).unwrap();
            IsWindowVisible(widget).as_bool()
        };
        if visible && rect.right > rect.left && ready(rect) {
            return rect;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "missing or suppressed widget {rect:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn check_region(widget: HWND, rect: RECT) {
    let center = POINT {
        x: (rect.left + rect.right) / 2,
        y: (rect.top + rect.bottom) / 2,
    };
    // SAFETY: Read-only hit testing. No physical input is injected into other
    // applications, even if they are underneath an excluded corner.
    unsafe {
        assert_eq!(WindowFromPoint(center), widget);
        for x in [rect.left + 1, rect.right - 2] {
            for y in [rect.top + 1, rect.bottom - 2] {
                let underlying = WindowFromPoint(POINT { x, y });
                assert_ne!(underlying, widget);
                let mut other = 0;
                let mut ours = 0;
                GetWindowThreadProcessId(underlying, Some(&mut other));
                GetWindowThreadProcessId(widget, Some(&mut ours));
                assert_ne!(other, 0);
                assert_ne!(ours, other);
            }
        }
    }
    println!(
        "Hit testing passed at {} × {} px",
        rect.right - rect.left,
        rect.bottom - rect.top
    );
}

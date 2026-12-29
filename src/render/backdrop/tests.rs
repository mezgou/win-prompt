//! Native diagnostics on a hidden synthetic window. No capture API is involved.

use std::time::{Duration, Instant};

use windows::UI::Composition::CompositionEffectBrush;
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, IsWindowVisible, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, WM_APP, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Interface, h, w};
use windows_future::AsyncStatus;

use super::*;
use crate::platform::dispatcher::Dispatcher;
use crate::render::{Layout, activate};

const MATERIAL: u32 = WM_APP + 4;

fn pump(hwnd: HWND, mut done: impl FnMut(u32) -> bool) {
    let start = Instant::now();
    let mut msg = MSG::default();
    let mut count = 0;

    while !done(count) {
        assert!(start.elapsed() < Duration::from_secs(3));
        // SAFETY: Only pump the test STA's queue, with a bounded wait.
        unsafe {
            if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.hwnd == hwnd && msg.message == MATERIAL {
                    count += 1;
                } else {
                    DispatchMessageW(&msg);
                }
            } else {
                MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
}

fn device(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;

    // SAFETY: Use the system adapter of the requested type, with an initialized
    // output slot for the owned device. No swap chain or desktop surface is used.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }

    device.ok_or_else(|| E_FAIL.into())
}

#[test]
#[ignore = "requires a Windows 11 desktop compositor with host backdrop support"]
fn hidden_clipped_host_loads_and_commits_without_exposing_pixels() -> Result<()> {
    // Keep the first STA alive until all three worker apartments have shut down.
    // The app owns its dispatcher for the entire UI lifetime.
    let _owner = Dispatcher::new()?;

    std::thread::spawn(|| {
        let _dispatcher = Dispatcher::new()?;
        assert!(crate::platform::Display::read().text >= 1.0);
        activate::<Compositor>()?.Close()
    })
    .join()
    .unwrap()?;

    // Fully tear down each worker STA. A second dispatcher must still be able
    // to activate the compositor and load both effects in this process.
    for _ in 0..2 {
        std::thread::spawn(exercise_host).join().unwrap()?;
    }

    Ok(())
}

fn exercise_host() -> Result<()> {
    let _dispatcher = Dispatcher::new()?;

    // SAFETY: The system's STATIC class needs no application procedure. No
    // WS_VISIBLE or activation request is ever issued for this isolated window.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Synthetic backdrop"),
            WS_POPUP,
            -32_000,
            -32_000,
            376,
            400,
            None,
            None,
            None,
            None,
        )?
    };
    let hwnd = DropGuard::new(hwnd, |hwnd| {
        // SAFETY: Only this test owns the hidden HWND, on this STA.
        let _ = unsafe { DestroyWindow(hwnd) };
    });

    // SAFETY: On success, the new region is transferred to this hidden window.
    unsafe {
        assert!(!IsWindowVisible(*hwnd).as_bool());
        let region = CreateRoundRectRgn(0, 0, 377, 401, 72, 72);
        if SetWindowRgn(*hwnd, Some(region), false) == 0 {
            let _ = DeleteObject(region.into());
            panic!("could not apply the synthetic window region");
        }
    }

    let compositor = activate::<Compositor>()?;
    let desktop: ICompositorDesktopInterop = compositor.cast()?;
    // SAFETY: The synthetic HWND and its STA outlive this target.
    let target = unsafe { desktop.CreateDesktopWindowTarget(*hwnd, false)? };
    let root = compositor.CreateContainerVisual()?;
    let clip = compositor.CreateRoundedRectangleGeometry()?;
    let pixels = Vector2 { X: 376.0, Y: 400.0 };
    root.SetSize(pixels)?;
    clip.SetSize(pixels)?;
    clip.SetCornerRadius(Vector2 { X: 36.0, Y: 36.0 })?;
    root.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;
    target.SetRoot(&root)?;

    let refresh = Refresh::new(*hwnd, MATERIAL);
    for scale in [1.0, 1.5, 2.0] {
        let mut layer = Layer::new(*hwnd, &compositor, &root, scale, refresh.clone())?;
        pump(*hwnd, |count| count == 1);
        assert!(layer.compact.ready()? && layer.expanded.ready()?);

        assert!(layer.apply(Glass::Expanded)?);
        let initial = layer.sprite.Brush()?;
        let source = initial
            .cast::<CompositionEffectBrush>()?
            .GetSourceParameter(h!("Backdrop"))?;
        assert!(layer.apply(Glass::Compact)?);
        assert_ne!(layer.sprite.Brush()?, initial);
        assert_eq!(
            layer.compact.brush.GetSourceParameter(h!("Backdrop"))?,
            source
        );
        assert!(layer.apply(Glass::Expanded)?);
        assert_eq!(layer.sprite.Brush()?, initial);

        let action = compositor.RequestCommitAsync()?;
        pump(*hwnd, |_| action.Status() != Ok(AsyncStatus::Started));
        action.GetResults()?;
        drop(layer);
        assert_eq!(root.Children()?.Count()?, 0);
    }

    refresh.disconnect();
    refresh.post()?;
    // SAFETY: The synthetic HWND is live and MSG is initialized for this STA.
    unsafe {
        let mut msg = MSG::default();
        assert!(!PeekMessageW(&mut msg, Some(*hwnd), MATERIAL, MATERIAL, PM_REMOVE).as_bool());
    }

    let warp = device(D3D_DRIVER_TYPE_WARP)?;
    assert!(Environment::new(*hwnd, MATERIAL, &warp).is_err());
    let hardware = device(D3D_DRIVER_TYPE_HARDWARE)?;
    let environment = Environment::new(*hwnd, MATERIAL, &hardware)?;
    let advanced = activate::<UISettings>()?.AdvancedEffectsEnabled()?;
    let allowed = environment.permits_glass();
    eprintln!("advanced effects {advanced}, permitted {allowed}");
    assert!(advanced || !allowed);
    let mut backdrop = Backdrop {
        environment: Some(environment),
        layer: None,
    };
    let mut layout = Layout::default();
    (layout.width, layout.height, layout.radius) = (376.0, 400.0, 36.0);
    let frame = Frame {
        layout: &layout,
        size: (376, 400),
        scale: 1.0,
        motion: &Default::default(),
        focus: None,
    };
    let tint = backdrop.update(&compositor, &root, &frame, false);
    if allowed {
        // The first pass may still be opaque while the system compiles the
        // effects. The native completion message must make both forms usable.
        pump(*hwnd, |count| count >= 1);
        assert_eq!(
            backdrop.update(&compositor, &root, &frame, false),
            Some(Glass::Expanded)
        );
        let mut compact = Layout::default();
        (compact.width, compact.height, compact.radius) = (368.0, 60.0, 30.0);
        let summary = Frame {
            layout: &compact,
            size: (368, 60),
            ..frame
        };
        assert_eq!(
            backdrop.update(&compositor, &root, &summary, false),
            Some(Glass::Compact)
        );
        let action = compositor.RequestCommitAsync()?;
        pump(*hwnd, |_| action.Status() != Ok(AsyncStatus::Started));
        action.GetResults()?;
        assert_eq!(root.Children()?.Count()?, 1);
        eprintln!("native glass active in expanded and compact");
    } else {
        assert_eq!(tint, None);
        assert!(backdrop.layer.is_none());
    }
    assert_eq!(backdrop.update(&compositor, &root, &frame, true), None);
    assert!(backdrop.layer.is_none());
    assert_eq!(root.Children()?.Count()?, 0);
    drop(backdrop);

    target.Close()?;
    compositor.Close()
}

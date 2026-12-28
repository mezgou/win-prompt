//! Measure premultiplied alpha on synthetic Direct2D bitmaps without any desktop read.

use std::slice;

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_MAP_OPTIONS_READ,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use super::*;
use crate::platform::dispatcher::Dispatcher;
use crate::render::Layout;
use crate::render::backdrop::Glass;

#[test]
fn synthetic_tint_retains_black_body_and_opaque_fallback() -> Result<()> {
    let _dispatcher = Dispatcher::new()?;
    let (_gpu, device) = graphics()?;
    let mut layout = Layout::default();
    for (form, width, height, radius) in [
        (Glass::Compact, 368.0, 60.0, 30.0),
        (Glass::Expanded, 376.0, 400.0, 36.0),
    ] {
        layout.width = width;
        layout.height = height;
        layout.radius = radius;
        for scale in [1.0, 1.5, 2.0] {
            let frame = Frame {
                layout: &layout,
                size: (
                    (layout.width * scale) as i32,
                    (layout.height * scale) as i32,
                ),
                scale,
                hover: None,
                pressed: None,
                focus: None,
            };
            let mut theme = Theme::resolve(false);
            let black = sample_alpha(&device, &frame, &theme)?;
            assert_eq!(black, [255; 3]);

            theme.glass = Some(form);
            let profile = sample_alpha(&device, &frame, &theme)?;
            eprintln!("{form:?} {scale}: {profile:?}");
            let (rim, center) = match form {
                Glass::Compact => (214, 250),
                Glass::Expanded => (222, 252),
            };
            assert!(profile[0].abs_diff(rim) <= 4);
            assert!(profile[1].abs_diff(242) <= 7);
            assert!(profile[2].abs_diff(center) <= 2);

            let mut contrast = Theme::resolve(true);
            contrast.glass = Some(form);
            assert_eq!(sample_alpha(&device, &frame, &contrast)?, [255; 3]);
        }
    }
    Ok(())
}

fn sample_alpha(device: &ID2D1Device, frame: &Frame<'_>, theme: &Theme) -> Result<[u8; 3]> {
    let size = D2D_SIZE_U {
        width: frame.size.0 as u32,
        height: frame.size.1 as u32,
    };
    let mut properties = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
        ..Default::default()
    };

    // SAFETY: Both bitmaps are private to this test, created on one device at
    // identical sizes. No mapped pointer outlives the read-only bitmap mapping.
    unsafe {
        let context = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let target = context.CreateBitmap(size, None, 0, &properties)?;
        properties.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
        let staging = context.CreateBitmap(size, None, 0, &properties)?;

        context.SetTarget(&target);
        context.BeginDraw();
        let painted = Canvas::new(
            &context,
            POINT::default(),
            frame.scale,
            theme,
            &mut Images::default(),
        )
        .and_then(|mut canvas| canvas.paint(frame));
        context.EndDraw(None, None)?;
        painted?;

        staging.CopyFromBitmap(None, &target, None)?;
        let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
        let sample = [0, (7.0 * frame.scale) as u32, size.height / 2].map(|y| {
            let start = mapped.bits.add(y as usize * mapped.pitch as usize);
            let row = slice::from_raw_parts(start, size.width as usize * 4);
            row[(size.width / 2) as usize * 4 + 3]
        });
        staging.Unmap()?;
        Ok(sample)
    }
}

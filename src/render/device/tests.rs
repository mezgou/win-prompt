//! Draw fabricated frames to isolated D2D bitmaps. These exercise the native
//! text and drawing code, not Composition clipping or desktop sampling.

use std::fs::{File, create_dir_all};
use std::io::BufWriter;
use std::path::Path;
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
use crate::app::view::{Sample, View};
use crate::app::{AppState, Command, Event};
use crate::platform::dispatcher::Dispatcher;
use crate::render::{Layout, Text};

#[test]
#[ignore = "writes synthetic native review images to target/review"]
fn draw_reference_states() {
    let _dispatcher = Dispatcher::new().unwrap();
    let (_gpu, device) = graphics().unwrap();
    let mut text = Text::new().unwrap();
    let folder = Path::new("target/review");
    create_dir_all(folder).unwrap();

    for name in ["standard", "weekly", "full", "low", "partial", "stale"] {
        let mut state = AppState::default();
        state.sample = Some(Sample::from_name(Some(name)));
        for form in ["compact", "expanded", "account", "usage"] {
            match form {
                "expanded" => state.update(Event::Command(Command::Open), &[]),
                "account" => state.update(Event::Command(Command::Account), &[]),
                "usage" => state.update(Event::Command(Command::Cost), &[]),
                _ => Default::default(),
            };
            let view = View::new(&state);
            let layout = Layout::measure(&view, &mut text).unwrap();
            let scale = 2.0;
            let size = (
                (scale * layout.width) as i32,
                (scale * layout.height) as i32,
            );
            let frame = Frame {
                layout: &layout,
                size,
                scale,
                hover: None,
                pressed: None,
                focus: None,
            };

            let pixels = draw(&device, &frame).unwrap();
            assert!(pixels.iter().filter(|v| **v > 170).count() > 900);
            let path = folder.join(format!("{name}-{form}.png"));
            let file = BufWriter::new(File::create(path).unwrap());
            let mut encoder = png::Encoder::new(file, size.0 as u32, size.1 as u32);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&pixels)
                .unwrap();
        }
    }
}

fn draw(device: &ID2D1Device, frame: &Frame<'_>) -> Result<Vec<u8>> {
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

    // SAFETY: Both bitmaps share this test's device and dimensions. All drawing
    // occurs in one session, ending before the copy. No HWND or screen is read.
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
            &Theme::resolve(false),
            &mut Images::default(),
        )
        .and_then(|mut canvas| canvas.paint(frame));
        context.EndDraw(None, None)?;
        painted?;

        staging.CopyFromBitmap(None, &target, None)?;
        let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
        let mut rgb = Vec::new();
        // One pitch per row, retaining only the initialized BGRA pixels.
        for y in 0..size.height {
            let start = mapped.bits.add(y as usize * mapped.pitch as usize);
            let row = slice::from_raw_parts(start, size.width as usize * 4);
            for pixel in row.as_chunks::<4>().0 {
                rgb.extend([pixel[2], pixel[1], pixel[0]]);
            }
        }
        staging.Unmap()?;
        Ok(rgb)
    }
}

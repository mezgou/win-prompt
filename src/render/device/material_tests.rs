//! Measure premultiplied alpha on synthetic Direct2D bitmaps without any desktop read.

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
                motion: &Default::default(),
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
    let rows = [0, (7.0 * frame.scale) as usize, frame.size.1 as usize / 2];
    let mut sample = [None; 3];
    tests::read_pixels(device, frame, theme, |y, row| {
        if let Some(index) = rows.iter().position(|&target| target == y) {
            sample[index] = Some(row[row.len() / 2][3]);
        }
    })?;
    Ok(sample.map(|alpha| alpha.expect("missing alpha sample row")))
}

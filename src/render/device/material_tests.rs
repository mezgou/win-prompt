//! Measure premultiplied alpha on synthetic Direct2D bitmaps without any desktop read.

use std::ops::Range;
use std::time::Duration;

use super::*;
use crate::app::view::{Sample, View};
use crate::app::{AppState, Command, Event};
use crate::domain::period::Period;
use crate::platform::dispatcher::Dispatcher;
use crate::render::backdrop::Glass;
use crate::render::layout::Paint;
use crate::render::{Layout, Motion, Text};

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
        for scale in [1.0, 1.25, 1.5, 2.0] {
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
    let outline = frame
        .motion
        .shape(frame.layout)
        .outline(frame.size, frame.scale);
    let rows = [0, (7.0 * frame.scale) as usize, frame.size.1 as usize / 2];
    let mut sample = [None; 3];
    tests::read_pixels(device, frame, theme, |y, row| {
        // The outermost covered pixel needs ink all the way around the
        // corners. Composition will attenuate it once more by the clip.
        if !theme.contrast {
            let x = outline.inset(y as i32) as usize;
            for edge in [x, row.len() - 1 - x] {
                assert!(row[edge][2] >= 8, "missing reflection at ({edge}, {y})");
            }
            // Both forms have a straight top. Compact has no straight sides.
            if y == frame.scale.ceil() as usize {
                assert_eq!(row[row.len() / 2][2], 0, "rim exceeds 1 DIP");
            }
        }
        if let Some(index) = rows.iter().position(|&target| target == y) {
            sample[index] = Some(row[row.len() / 2][3]);
        }
    })?;
    Ok(sample.map(|alpha| alpha.expect("missing alpha sample row")))
}

struct Bitmap {
    width: usize,
    pixels: Vec<[u8; 4]>,
}

impl Bitmap {
    fn draw(device: &ID2D1Device, frame: &Frame<'_>, theme: &Theme) -> Result<Self> {
        let width = frame.size.0 as usize;
        let mut pixels = Vec::with_capacity(width * frame.size.1 as usize);
        tests::read_pixels(device, frame, theme, |_, row| {
            pixels.extend(row.iter().map(|&[b, g, r, a]| [r, g, b, a]));
        })?;
        Ok(Self { width, pixels })
    }

    fn at(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels[y * self.width + x]
    }

    fn split(&self, x: usize) -> [u8; 3] {
        if x < self.width / 2 {
            [255, 0, 0]
        } else {
            [0, 0, 255]
        }
    }
}

// Composite a premultiplied pixel over a flat part of the synthetic backdrop.
fn over(pixel: [u8; 4], backdrop: [u8; 3]) -> [u8; 3] {
    std::array::from_fn(|i| {
        let transmitted = u16::from(255 - pixel[3]) * u16::from(backdrop[i]) / 255;
        pixel[i].saturating_add(transmitted as u8)
    })
}

fn luminance(rgb: [u8; 3]) -> f32 {
    let [r, g, b] = rgb.map(|channel| {
        let c = f32::from(channel) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[test]
fn local_glass_transmits_hue_without_tinting_ink_or_losing_contrast() -> Result<()> {
    let _dispatcher = Dispatcher::new()?;
    let (_gpu, device) = graphics()?;
    let mut state = AppState::new(Some(Sample::Standard), false);
    state.update(Event::Command(Command::Open), &[]);
    let mut text = Text::new()?;
    let layout = Layout::measure(&View::new(&state), &mut text)?;
    let motion = Motion::default();
    // Sample the standard 376 × 400 DIP card at 2x to resolve glyph interiors.
    assert_eq!((layout.width, layout.height), (376.0, 400.0));
    let draw = |layout: &Layout, motion: &Motion, focus, theme: &Theme| {
        let frame = Frame {
            layout,
            size: (752, 800),
            scale: 2.0,
            motion,
            focus,
        };
        Bitmap::draw(&device, &frame, theme)
    };
    let mut theme = Theme::resolve(false);
    let opaque = draw(&layout, &motion, None, &theme)?;
    let mut contrast = Theme::resolve(true);
    contrast.glass = Some(Glass::Expanded);
    let system = draw(&layout, &motion, None, &contrast)?;
    theme.glass = Some(Glass::Expanded);
    let ink = draw(&layout, &motion, Some(Command::Collapse), &theme)?;

    // Sample the identical material beneath actual DirectWrite glyphs, the
    // inward arrows and focus. No text antialiasing is mistaken for contrast.
    let mut clear = Layout::measure(&View::new(&state), &mut text)?;
    clear
        .elements
        .retain(|e| !matches!(e.paint, Paint::Text(..) | Paint::Symbol(_)));
    let face = draw(&clear, &motion, None, &theme)?;
    let body = face.at(376, 506);
    assert!(body[3] >= 250);
    for (x, y) in [(92, 570), (308, 570), (666, 570), (676, 76)] {
        assert_eq!(opaque.at(x, y)[3], 255);
        assert_eq!(system.at(x, y)[3], 255);
        let pixel = face.at(x, y);
        let [red, _, blue] = over(pixel, face.split(x));
        assert!((210..=235).contains(&pixel[3]));
        assert!(if x < 376 {
            red > blue + 16
        } else {
            blue > red + 16
        });
    }
    assert!(face.at(92, 570)[0] > face.at(308, 570)[0] + 16);

    let secondary = [184, 187, 197];
    check_ink(&ink, &face, 58..270, 538..602, [255; 3], 4.5);
    check_ink(&ink, &face, 270..694, 538..602, secondary, 4.5);
    check_ink(&ink, &face, 660..692, 60..92, [255; 3], 3.0);
    check_ink(&ink, &face, 634..718, 34..118, [197, 220, 255], 3.0);

    // At 20 ms on the return from This month the left arc crosses 7 days.
    // Hold the pointer there through a keyboard change, including mid-press.
    state.update(Event::Command(Command::Select(Period::ThisMonth)), &[]);
    let month = Layout::measure(&View::new(&state), &mut text)?;
    let ms = Duration::from_millis;
    let week = Some(Command::Select(Period::SevenDays));
    for (hover, pressed, color) in [
        (None, None, secondary),
        (week, None, [201, 204, 213]),
        (week, week, [219, 221, 230]),
    ] {
        let mut slide = Motion::default();
        slide.sample(ms(0), None, hover, pressed);
        slide.select(ms(0), &month, &layout);
        slide.sample(ms(20), Some(ms(5)), hover, pressed);
        let moving = draw(&layout, &slide, None, &theme)?;
        let behind = draw(&clear, &slide, None, &theme)?;
        check_ink(&moving, &behind, 270..482, 538..602, color, 4.5);
    }
    Ok(())
}

fn check_ink(
    ink: &Bitmap,
    face: &Bitmap,
    columns: Range<usize>,
    rows: Range<usize>,
    color: [u8; 3],
    minimum: f32,
) {
    let mut worst = f32::INFINITY;
    let mut samples = 0;
    for y in rows {
        for x in columns.clone() {
            let [r, g, b, a] = ink.at(x, y);
            let rgb = [r, g, b];
            // Allow one rounding step in the wash. Measure the actual ink.
            if a != 255
                || rgb
                    .into_iter()
                    .zip(color)
                    .any(|(c, target)| c.abs_diff(target) > 1)
            {
                continue;
            }
            samples += 1;
            for bg in [[0; 3], [255; 3], face.split(x)] {
                let behind = over(face.at(x, y), bg);
                worst = worst.min((luminance(rgb) + 0.05) / (luminance(behind) + 0.05));
            }
        }
    }
    eprintln!("{color:?} at {columns:?}: {samples} samples, {worst:.2}:1");
    assert!(samples >= 10 && worst >= minimum);
}

#[test]
fn fading_controls_reveal_the_backdrop_without_fading_the_body() -> Result<()> {
    let _dispatcher = Dispatcher::new()?;
    let (_gpu, device) = graphics()?;
    let mut text = Text::new()?;
    let mut state = AppState::new(Some(Sample::Standard), false);
    let compact = Layout::measure(&View::new(&state), &mut text)?;
    state.update(Event::Command(Command::Open), &[]);
    let expanded = Layout::measure(&View::new(&state), &mut text)?;
    let mut theme = Theme::resolve(false);
    theme.glass = Some(Glass::Expanded);
    let mut motion = Motion::default();
    motion.change_form(Duration::ZERO, compact, &expanded, true, (false, false));
    let ms = Duration::from_millis;
    for (time, range) in [(120, 232..=242), (180, 218..=225), (220, 218..=225)] {
        motion.sample(ms(time), Some(ms(5)), None, None);
        let shape = motion.shape(&expanded);
        let frame = Frame {
            layout: &expanded,
            size: (shape.width.round() as i32, shape.height.round() as i32),
            scale: 1.0,
            motion: &motion,
            focus: None,
        };
        let image = Bitmap::draw(&device, &frame, &theme)?;
        assert!(image.at(188, 253)[3] >= 250);
        assert!(range.contains(&image.at(46, 285)[3]), "{time} ms");
        assert!(range.contains(&image.at(338, 38)[3]), "{time} ms");
    }
    assert!(motion.delay(ms(220)).is_none());
    Ok(())
}

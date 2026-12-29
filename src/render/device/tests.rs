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
            render_view(&device, &mut text, folder, &format!("{name}-{form}"), view);
        }
    }
}

fn render_view(device: &ID2D1Device, text: &mut Text, folder: &Path, name: &str, view: View) {
    let mut layout = Layout::measure(&view, text).unwrap();
    layout.fit(480.0, 0.0, view.focus);
    render_layout(device, folder, name, &layout, 2.0, false, None);
}

fn render_layout(
    device: &ID2D1Device,
    folder: &Path,
    name: &str,
    layout: &Layout,
    scale: f32,
    contrast: bool,
    focus: Option<Command>,
) {
    let size = (
        (scale * layout.width).round() as i32,
        (scale * layout.height).round() as i32,
    );
    let frame = Frame {
        layout,
        size,
        scale,
        motion: &Default::default(),
        focus,
    };

    let pixels = draw(device, &frame, contrast).unwrap();
    assert!(pixels.iter().filter(|v| **v > 170).count() > 900);
    if let Some(command) = focus {
        let target = layout
            .targets
            .iter()
            .find(|t| t.command == Some(command))
            .unwrap();
        let visible = layout.visible(target.bounds).unwrap();
        let offset = match command {
            Command::Open => 3.0,
            Command::Collapse => -1.0,
            _ => -3.0,
        };
        let x = ((visible.x + offset) * scale).round() as usize;
        let y = ((visible.y + visible.h / 2.0) * scale).round() as usize;
        let index = 3 * (y * size.0 as usize + x);
        assert_eq!(&pixels[index..index + 3], &[0xc5, 0xdc, 0xff], "{name}");
    }
    let path = folder.join(format!("{name}.png"));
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

#[test]
#[ignore = "writes synthetic text-size and display-scale images to target/review"]
fn draw_adaptive_states() {
    let _dispatcher = Dispatcher::new().unwrap();
    let (_gpu, device) = graphics().unwrap();
    let mut text = Text::new().unwrap();
    let folder = Path::new("target/review");
    create_dir_all(folder).unwrap();

    for (name, dpi, size, width, logo, contrast) in [
        ("text-only", 1.0, 1.0, 1920.0, false, false),
        ("contrast", 1.25, 1.25, 480.0, false, true),
        ("large", 1.5, 2.0, 1920.0, true, false),
        ("narrow", 1.0, 2.0, 320.0, false, false),
        ("static", 2.0, 2.25, 376.0, false, false),
    ] {
        if name == "static" {
            text.use_fallback();
        }
        let mut state = AppState::new(Some(Sample::Full), false);
        for (page, action) in [
            ("compact", None),
            ("expanded", Some(Command::Open)),
            ("usage", Some(Command::Cost)),
        ] {
            if let Some(command) = action {
                state.update(Event::Command(command), &[]);
            }
            let view = View::new(&state);
            let mut layout =
                Layout::measure_in(&view, &mut text, (width, 1080.0), size, logo).unwrap();
            layout.fit(1080.0, 0.0, view.focus);

            render_layout(
                &device,
                folder,
                &format!("{name}-{page}"),
                &layout,
                dpi,
                contrast,
                None,
            );
        }
    }
}

#[test]
#[ignore = "writes synthetic keyboard focus outlines to target/review"]
fn draw_focus_states() {
    use crate::domain::period::Period;

    let _dispatcher = Dispatcher::new().unwrap();
    let (_gpu, device) = graphics().unwrap();
    let mut text = Text::new().unwrap();
    let folder = Path::new("target/review");
    create_dir_all(folder).unwrap();

    for (form, width, height, size) in [
        ("standard", 376.0, 400.0, 1.0),
        ("short", 320.0, 234.0, 2.0),
    ] {
        let mut state = AppState::new(Some(Sample::Standard), false);
        for (name, focus) in [
            ("open", Command::Open),
            ("account", Command::Account),
            ("collapse", Command::Collapse),
            ("period", Command::Select(Period::Today)),
            ("cost", Command::Cost),
            ("back", Command::Back),
            ("price", Command::PriceSection),
        ] {
            if focus == Command::Account {
                state.update(Event::Command(Command::Open), &[]);
            } else if focus == Command::Back {
                state.update(Event::Command(Command::Cost), &[]);
            }
            let view = View::new(&state);
            let mut layout =
                Layout::measure_in(&view, &mut text, (width, height), size, false).unwrap();
            layout.fit(height, 0.0, Some(focus));

            render_layout(
                &device,
                folder,
                &format!("focus-{form}-{name}"),
                &layout,
                2.0,
                false,
                Some(focus),
            );
        }
    }
}

#[test]
#[ignore = "renders native opacity layers at both form endpoints and through the fade"]
fn form_fades_inside_the_visible_clip() {
    use crate::render::Motion;
    use std::time::Duration;

    let _dispatcher = Dispatcher::new().unwrap();
    let (_gpu, device) = graphics().unwrap();
    let mut text = Text::new().unwrap();
    let mut state = AppState::new(Some(Sample::Standard), false);
    let compact = Layout::measure(&View::new(&state), &mut text).unwrap();
    state.update(Event::Command(Command::Open), &[]);
    let expanded = Layout::measure(&View::new(&state), &mut text).unwrap();

    let mut motion = Motion::default();
    motion.change_form(Duration::ZERO, compact, &expanded, true, (true, true));
    for (time, range) in [
        (0, 225..=255),
        (30, 110..=145),
        (60, 0..=80),
        (120, 110..=145),
        (180, 225..=255),
        (220, 225..=255),
    ] {
        motion.sample(
            Duration::from_millis(time),
            Some(Duration::from_millis(16)),
            None,
            None,
        );
        let shape = motion.shape(&expanded);
        let size = (
            (shape.width * 1.5).round() as i32,
            (shape.height * 1.5).round() as i32,
        );
        let frame = Frame {
            layout: &expanded,
            size,
            scale: 1.5,
            motion: &motion,
            focus: None,
        };
        let pixels = draw(&device, &frame, false).unwrap();
        let peak = *pixels.iter().max().unwrap();
        assert!(range.contains(&peak), "time={time} peak={peak}");
    }
}

#[test]
#[ignore = "measures the application icon in synthetic Direct2D frames"]
fn app_icon_retains_its_edge_on_black() {
    use crate::render::layout::{Paint, Symbol};

    let _dispatcher = Dispatcher::new().unwrap();
    let (_gpu, device) = graphics().unwrap();
    let mut text = Text::new().unwrap();
    let mut state = AppState::default();
    let mut faintest = u8::MAX;

    for expanded in [false, true] {
        if expanded {
            state.update(Event::Command(Command::Open), &[]);
        }
        let view = View::new(&state);
        let mut layout = Layout::measure(&view, &mut text).unwrap();
        layout.fit(480.0, 0.0, None);
        let icon = layout
            .elements
            .iter()
            .find(|e| matches!(e.paint, Paint::Symbol(Symbol::Icon)))
            .expect("disconnected identity")
            .bounds;

        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let size = (
                (scale * layout.width).ceil() as i32,
                (scale * layout.height).ceil() as i32,
            );
            let pixels = draw(
                &device,
                &Frame {
                    layout: &layout,
                    size,
                    scale,
                    motion: &Default::default(),
                    focus: None,
                },
                false,
            )
            .unwrap();
            let level = |x: f32, y: f32| {
                let column = ((icon.x + x) * scale).floor() as i32;
                let row = ((icon.y + y) * scale).floor() as i32;
                pixels[(3 * (row * size.0 + column) + 1) as usize]
            };

            // Sample each side across two DIP, allowing for subpixel placement.
            let mut rim = [0; 4];
            for step in 0..8 {
                let d = step as f32 * 0.25 + 0.125;
                let mid = icon.w / 2.0;
                let samples = [
                    level(mid, d),
                    level(mid, icon.h - d),
                    level(d, mid),
                    level(icon.w - d, mid),
                ];
                for (peak, sample) in rim.iter_mut().zip(samples) {
                    *peak = (*peak).max(sample);
                }
            }
            println!("expanded={expanded} scale={scale} rim={rim:?}");
            faintest = faintest.min(*rim.iter().min().unwrap());
            assert!(level(icon.w * 0.28, icon.h * 0.35) > 200);
            assert!(level(-1.0, icon.h / 2.0) < 20);
        }
    }

    assert!(faintest >= 42, "a side disappeared on black ({faintest})");
}

#[test]
#[ignore = "writes synthetic consent and account images to target/review"]
fn draw_account_states() {
    use crate::app::connection::Location;
    use crate::app::preferences::{Operation, Outcome, Registration};
    use crate::app::{Binding, Preferences};
    use crate::domain::account::{
        AccountKind, AccountSnapshot, Bucket, Identity, Limits, Slot, Window,
    };

    let _dispatcher = Dispatcher::new().unwrap();
    let (_gpu, device) = graphics().unwrap();
    let mut text = Text::new().unwrap();
    let folder = Path::new("target/review");
    create_dir_all(folder).unwrap();
    let mut capture = |name: &str, state: &AppState| {
        render_view(&device, &mut text, folder, name, View::new(state))
    };
    let mut state = AppState::default();
    let binding = Binding {
        home: [4; 32],
        cli: [5; 32],
    };
    state.update(Event::Accepted(Operation::Read), &[]);
    state.update(
        Event::Completed(Outcome::Read(
            Ok(Preferences::default()),
            Registration::Absent,
        )),
        &[],
    );
    state.update(Event::Command(Command::Open), &[]);
    capture("first-run", &state);

    state.update(Event::Command(Command::Connect), &[]);
    state.update(Event::Accepted(state.pending().unwrap()), &[]);
    let location = Location {
        path: r"C:\Users\Example\.codex".into(),
        binding,
    };
    state.update(Event::Completed(Outcome::Location(Ok(location))), &[]);
    capture("connect", &state);
    state.update(Event::Command(Command::Grant), &[]);
    state.update(Event::Accepted(state.pending().unwrap()), &[]);
    state.update(Event::Completed(Outcome::Saved(true)), &[]);
    let request = state.connection.account.due(state.clock.now).unwrap();
    state.update(Event::Started(request), &[]);
    let window = |slot, remaining, duration_mins, resets_at| Window {
        slot,
        remaining: Some(remaining),
        duration_mins: Some(duration_mins),
        resets_at: Some(resets_at),
    };
    let bucket = Bucket {
        id: "codex".into(),
        name: Some("Codex".into()),
        windows: vec![
            window(Slot::Primary, 100, 300, 9780),
            window(Slot::Secondary, 38, 10_080, 302_400),
        ],
        ..Default::default()
    };
    let data = AccountSnapshot {
        kind: AccountKind::ChatGpt,
        plan: Some("Example team plan with a long display name".into()),
        identity: Identity::default(),
        limits: Ok(Limits {
            buckets: vec![
                bucket,
                Bucket {
                    id: "Alternative".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }),
        activity: None,
    };
    state.update(Event::Observed(request, Ok(data).into()), &[]);
    capture("account-details", &state);
    state.update(Event::Escape, &[]);
    capture("account-summary", &state);
    state.update(Event::Escape, &[]);
    capture("account-compact", &state);

    state.update(Event::Completed(Outcome::Changed), &[]);
    capture("settings-compact", &state);
    state.update(Event::Command(Command::Open), &[]);
    capture("settings-review", &state);
    state.update(Event::Command(Command::Account), &[]);
    capture("settings-account", &state);
}

fn draw(device: &ID2D1Device, frame: &Frame<'_>, contrast: bool) -> Result<Vec<u8>> {
    let mut rgb = Vec::new();
    read_pixels(device, frame, &Theme::resolve(contrast), |_, row| {
        for &[blue, green, red, _] in row {
            rgb.extend([red, green, blue]);
        }
    })?;
    Ok(rgb)
}

impl Frame<'_> {
    pub(crate) fn rasterizer() -> Result<impl Fn(&Frame<'_>) -> Result<Vec<u8>>> {
        let (_gpu, device) = graphics()?;
        Ok(move |frame: &Frame<'_>| draw(&device, frame, false))
    }
}

/// Read only initialized BGRA pixels. The row borrow cannot escape the bitmap mapping.
pub(super) fn read_pixels(
    device: &ID2D1Device,
    frame: &Frame<'_>,
    theme: &Theme,
    mut read_row: impl FnMut(usize, &[[u8; 4]]),
) -> Result<()> {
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

    // SAFETY: Both bitmaps share this thread's test device and dimensions. Finish
    // drawing before the copy. Each row has size.width initialized BGRA pixels
    // aligned for [u8; 4]. Skip pitch padding and unmap even if the reader panics.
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
        let unmap = DropGuard::new(&staging, |bitmap| {
            let _ = bitmap.Unmap();
        });
        for y in 0..size.height as usize {
            let start = mapped.bits.add(y * mapped.pitch as usize);
            let row = slice::from_raw_parts(start.cast(), size.width as usize);
            read_row(y, row);
        }
        DropGuard::dismiss(unmap).Unmap()
    }
}

#[test]
#[ignore = "writes synthetic consent and history images to target/review"]
fn draw_history_states() {
    use crate::app::Preferences;
    use crate::app::history::{Folder, Observation};
    use crate::app::preferences::{Operation, Outcome, Registration};
    use crate::domain::period::Period;
    use crate::domain::usage::{Gap, Totals, UsageSnapshot};

    let _dispatcher = Dispatcher::new().unwrap();
    let (_gpu, device) = graphics().unwrap();
    let mut text = Text::new().unwrap();
    let folder = Path::new("target/review");
    create_dir_all(folder).unwrap();
    let mut capture = |name: &str, state: &AppState| {
        render_view(&device, &mut text, folder, name, View::new(state))
    };
    let mut state = AppState::default();
    let instant = "2026-12-27T14:30:00Z".parse::<jiff::Timestamp>().unwrap();
    state.clock.now.unix = instant.as_second();
    state.update(Event::Accepted(Operation::Read), &[]);
    state.update(
        Event::Completed(Outcome::Read(
            Ok(Preferences::default()),
            Registration::Absent,
        )),
        &[],
    );
    state.update(Event::Command(Command::EnableHistory), &[]);
    state.update(Event::Accepted(state.pending().unwrap()), &[]);
    let preview = Folder {
        path: r"C:\Users\Example\.codex".into(),
        scope: [1; 32],
    };
    state.update(Event::Completed(Outcome::Folder(Ok(preview))), &[]);
    capture("history-permission", &state);

    state.update(Event::Command(Command::GrantHistory), &[]);
    state.update(Event::Accepted(state.pending().unwrap()), &[]);
    state.update(Event::Completed(Outcome::Saved(true)), &[]);
    state.update(Event::Escape, &[]);
    capture("history-loading", &state);

    let plan = state.history.plan().unwrap();
    let day = plan.zone.to_datetime(instant).date();
    let summary = |period| UsageSnapshot {
        period,
        start: day,
        end: day,
        cutoff_ms: instant.as_millisecond(),
        totals: Some(Totals {
            ordinary_input: 1_000,
            cache_reads: 4_000,
            cache_writes: 7_000,
            output: 2_600,
            reasoning: 600,
            tokens: 14_600,
            priced_tokens: 14_600,
            trillionths: Some(46_300_000_000),
        }),
        gaps: vec![],
        indexing: false,
        catalog_date: "2026-12-27",
    };
    let mut summaries = Period::ALL.map(summary);
    summaries[1].gaps.push(Gap::Archive);
    summaries[2].totals.as_mut().unwrap().trillionths = Some(u128::MAX);
    let observed = Observation {
        ticket: plan.ticket,
        sequence: 1,
        watching: true,
        summaries: Box::new(summaries),
    };
    state.update(Event::UsageObserved(observed), &[]);
    capture("history-total", &state);
    state.update(Event::Command(Command::Cost), &[]);
    capture("history-details", &state);
    state.update(Event::Command(Command::DisableHistory), &[]);
    capture("history-remove", &state);
    state.update(Event::Escape, &[]);
    state.update(Event::Escape, &[]);
    state.update(Event::Command(Command::Select(Period::SevenDays)), &[]);
    capture("history-incomplete", &state);
    state.update(Event::Command(Command::Select(Period::ThisMonth)), &[]);
    capture("history-extreme", &state);
}

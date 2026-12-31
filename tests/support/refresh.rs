//! Replay only fabricated worker replies. No worker, file or live desktop input is needed.

use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use super::*;
use crate::account_fixture::{BINDING, snapshot};
use crate::app::Preferences;
use crate::app::history::Observation;
use crate::app::preferences::Operation;
use crate::app::presentation::Desktop;
use crate::app::schedule::Request;
use crate::domain::account::{AccountSnapshot, Slot, Window};
use crate::domain::period::Period;
use crate::domain::usage::{Totals, UsageSnapshot};
use crate::platform::accessibility::desktop;
use crate::platform::dispatcher::Dispatcher;

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

fn send(ui: &mut Ui, t: u64, event: Event) {
    let now = Now {
        unix: (t / 1000) as i64,
        elapsed: ms(t),
    };
    let clock = Clock {
        now,
        zone: TimeZone::UTC,
    };
    ui.dispatch_at(event, clock);
}

fn desktop_event(expand: bool) -> Event {
    Event::Desktop {
        observation: Desktop {
            desktop: expand,
            ..Default::default()
        },
        external_change: true,
    }
}

fn widget(expanded: bool, dpi: u32, far: bool) -> Result<Ui> {
    let mut ui = Ui::new(None, false)?;
    ui.monitor = ui.monitor.with_dpi(dpi);
    // Keep the scripted replies and reversals on their original 16 ms grid.
    ui.frame_interval = ms(16);
    ui.display.text = 1.0;
    ui.display.contrast = false;
    ui.display.always_show_focus = false;
    ui.display.animations = false;
    let mut prefs = Preferences {
        account: Some(BINDING),
        history: Some([3; 32]),
        ..Default::default()
    };
    prefs.anchor.right = far;
    prefs.anchor.bottom = far;
    send(&mut ui, 0, Event::Accepted(Operation::Read));
    let loaded = Outcome::Read(Ok(prefs), Registration::Absent);
    send(&mut ui, 0, Event::Completed(loaded));
    send(&mut ui, 0, desktop_event(expanded));
    Ok(ui)
}

fn start(ui: &mut Ui, t: u64) -> Request {
    send(ui, t, Event::Command(Command::Refresh));
    let request = ui.state.connection.account.due(ui.state.clock.now).unwrap();
    send(ui, t, Event::Started(request));
    request
}

fn quota(value: u8) -> AccountSnapshot {
    let mut account = snapshot("workspace");
    let buckets = &mut account.limits.as_mut().unwrap().buckets;
    buckets.truncate(1);
    buckets[0].windows = vec![
        Window {
            slot: Slot::Primary,
            duration_mins: Some(300),
            remaining: Some(value),
            resets_at: Some(600),
        },
        Window {
            slot: Slot::Secondary,
            duration_mins: Some(10080),
            remaining: Some(38),
            resets_at: Some(300_040),
        },
    ];
    account
}

fn observe(ui: &mut Ui, t: u64, request: Request, response: AccountSnapshot) {
    send(ui, t, Event::Observed(request, Ok(response).into()));
}

fn history(ui: &mut Ui, t: u64, tokens: u64, cents: u128) {
    let day = jiff::civil::date(1970, 1, 1);
    let summary = |period: Period| {
        let tokens = tokens + period.index() as u64 * 10_000;
        UsageSnapshot {
            period,
            start: day,
            end: day,
            cutoff_ms: t as i64,
            totals: Some(Totals {
                tokens,
                priced_tokens: tokens,
                trillionths: Some((cents + period.index() as u128 * 20_000) * 10_000_000_000),
                ..Default::default()
            }),
            gaps: vec![],
            indexing: false,
            catalog_date: "2026-12-27",
        }
    };
    let reply = Observation {
        ticket: ui.state.history.plan().unwrap().ticket,
        sequence: t,
        watching: true,
        summaries: Box::new(Period::ALL.map(summary)),
    };
    send(ui, t, Event::UsageObserved(reply));
}

fn totals(ui: &Ui) -> (&str, &str) {
    let usage = ui.view.as_ref().unwrap().usage.as_ref().unwrap();
    (&usage.tokens, &usage.cost)
}

fn submit(ui: &mut Ui, t: u64) -> Result<bool> {
    let submitted = ui.present_at(|| ms(t))?;
    let mut bounds = RECT::default();
    // SAFETY: Only inspect the live synthetic HWND on its own private desktop and STA.
    unsafe { GetWindowRect(ui.host.widget(), &mut bounds)? };
    assert_eq!(bounds, ui.bounds);
    let view = ui.view.as_ref().unwrap();
    assert!(view == &View::new(&ui.state));
    Ok(submitted)
}

fn frame(ui: &Ui) -> Frame<'_> {
    let b = ui.bounds;
    Frame {
        layout: &ui.layout,
        size: (b.right - b.left, b.bottom - b.top),
        scale: ui.scale(),
        motion: &ui.motion,
        focus: ui.submitted_focus,
    }
}

// Compare the real Direct2D fill with an immediate render of the same facts.
// Only the first meter and its glow may differ, including on the first frame.
#[test]
#[ignore = "uses a private Windows desktop and native Direct2D bitmaps"]
fn quota_fill_frames() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let raster = Frame::rasterizer()?;
        for (expanded, count) in [(false, 1), (false, 2), (true, 1), (true, 2)] {
            let mut ui = widget(expanded, 96, true)?;
            ui.display.animations = true;
            let response = |percent| {
                let mut reply = quota(percent);
                reply.limits.as_mut().unwrap().buckets[0]
                    .windows
                    .truncate(count);
                reply
            };
            let request = start(&mut ui, 0);
            observe(&mut ui, 1, request, response(0));
            history(&mut ui, 2, 1000, 100);
            assert!(submit(&mut ui, 2)?);
            assert_eq!(ui.motion.delay(ms(2)), None);
            let bounds = ui.bounds;
            let access = ui.host.access.clone();
            for (at, percent) in [(5000, 100), (10000, 0)] {
                let request = start(&mut ui, at);
                observe(&mut ui, at, request, response(percent));
                assert!(submit(&mut ui, at)?);
                assert_eq!(ui.motion.delay(ms(at)), Some(ms(16)));
                let unchanged = access.assert_quota(expanded, percent)?;
                let view = ui.view.as_ref().unwrap();
                assert!(view.tray_summary().contains(&format!("5h {percent}% left")));
                assert_eq!(totals(&ui), ("1K", "≈ $1.00"));
                let expected = Layout::measure(&View::new(&ui.state), ui.text.as_mut().unwrap())?;
                let settled = raster(&Frame {
                    motion: &Motion::default(),
                    layout: &expected,
                    ..frame(&ui)
                })?;
                let (expected, tail) = settled.as_chunks::<3>();
                assert!(tail.is_empty());
                let meter = ui.layout.first_meter_ink();
                let difference = |ui: &Ui| -> Result<usize> {
                    assert_eq!(ui.bounds, bounds);
                    assert!(!ui.motion.moving());
                    let current = frame(ui);
                    let pixels = raster(&current)?;
                    let (actual, tail) = pixels.as_chunks::<3>();
                    assert!(tail.is_empty());
                    assert_eq!(actual.len(), expected.len());
                    let width = current.size.0 as usize;
                    let mut changed = 0;
                    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
                        if a != b {
                            let x = (i % width) as f32;
                            let y = (i / width) as f32;
                            assert!(meter.contains((x, y)), "unrelated pixel at {x},{y}");
                            changed += 1;
                        }
                    }
                    Ok(changed)
                };
                let initial = difference(&ui)?;
                assert!(submit(&mut ui, at + 80)?);
                let halfway = difference(&ui)?;
                assert!(halfway > 0 && halfway < initial);
                assert!(submit(&mut ui, at + 160)?);
                assert_eq!(difference(&ui)?, 0);
                assert_eq!(ui.motion.delay(ms(at + 160)), None);
                assert!(!submit(&mut ui, at + 161)?);
                unchanged()?;
            }
        }
        Ok(())
    })
}

#[test]
#[ignore = "uses a private Windows desktop and simulated UI policy changes"]
fn quota_fill_cancellation() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let mut ui = widget(true, 96, true)?;
        let request = start(&mut ui, 0);
        observe(&mut ui, 1, request, quota(74));
        assert!(submit(&mut ui, 1)?);
        let change = |ui: &mut Ui, t, percent| -> Result<()> {
            let request = start(ui, t);
            observe(ui, t, request, quota(percent));
            assert!(submit(ui, t)?);
            assert!(submit(ui, t + 32)?);
            assert!(ui.motion.delay(ms(t + 32)).is_some());
            Ok(())
        };
        let stopped = |ui: &mut Ui, t| -> Result<()> {
            assert!(submit(ui, t)?);
            assert_eq!(ui.motion.delay(ms(t)), None);
            assert!(!submit(ui, t + 1)?);
            Ok(())
        };

        // Explicit On overrides the disabled system setting, never high contrast.
        let animations = |mode| Event::Command(Command::Animations(mode));
        send(&mut ui, 2, animations(EffectMode::On));
        change(&mut ui, 5000, 60)?;
        send(&mut ui, 5040, animations(EffectMode::Off));
        stopped(&mut ui, 5040)?;
        send(&mut ui, 5050, animations(EffectMode::On));
        change(&mut ui, 10000, 50)?;
        ui.update_display(
            Display {
                contrast: true,
                ..ui.display
            },
            false,
        );
        stopped(&mut ui, 10040)?;
        ui.update_display(
            Display {
                contrast: false,
                ..ui.display
            },
            false,
        );
        stopped(&mut ui, 10050)?;

        // The Account button stays actionable while only the bar is changing.
        change(&mut ui, 15000, 40)?;
        let point = POINT {
            x: ui.bounds.left + 40,
            y: ui.bounds.top + 38,
        };
        ui.handle(window::Event::Pointer(
            Pointer::Move { left_down: false },
            point,
        ));
        assert_eq!(ui.hover, Some(Command::Account));
        send(&mut ui, 15040, Event::Command(Command::Account));
        stopped(&mut ui, 15040)?;
        assert_eq!(ui.state.page, crate::app::Page::Account);
        send(&mut ui, 15050, Event::Command(Command::Back));
        stopped(&mut ui, 15050)?;

        change(&mut ui, 20000, 30)?;
        send(
            &mut ui,
            20040,
            Event::Desktop {
                observation: Desktop {
                    locked: true,
                    ..Default::default()
                },
                external_change: true,
            },
        );
        assert!(!ui.present_at(|| ms(20040))?);
        assert!(ui.view.is_none());
        assert_eq!(ui.motion.delay(ms(20040)), None);
        send(&mut ui, 20050, desktop_event(true));
        stopped(&mut ui, 20050)?;
        change(&mut ui, 25000, 20)?;
        send(&mut ui, 25040, Event::Command(Command::Disconnect));
        stopped(&mut ui, 25040)?;
        assert!(ui.view.as_ref().unwrap().limits.is_empty());
        Ok(())
    })
}

#[test]
#[ignore = "uses a private Windows desktop, synthetic DPI and native Direct2D bitmaps"]
fn widget_scale_settles_an_expansion_and_reflows_large_text() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let raster = Frame::rasterizer()?;
        let mut ui = Ui::new(Some(Sample::Standard), false)?;
        ui.monitor = ui.monitor.with_dpi(120);
        ui.display.text = 1.0;
        ui.display.contrast = false;
        ui.display.animations = true;
        ui.frame_interval = ms(16);
        assert!(submit(&mut ui, 0)?);
        let compact = ui.bounds;
        send(&mut ui, 1, Event::Command(Command::Open));
        assert!(submit(&mut ui, 1)?);
        assert!(submit(&mut ui, 65)?);
        assert!(ui.motion.moving());

        // The next frame is the final, newly measured card. No stale
        // surface, pointer fade, wake or inaccessible intermediate targets.
        let resize = |choice| Event::Command(Command::Scale(choice));
        send(&mut ui, 66, resize(WidgetScale::Percent80));
        assert!(submit(&mut ui, 66)?);
        assert_eq!(frame(&ui).size, (376, 400));
        assert_eq!(
            (ui.bounds.right, ui.bounds.bottom),
            (compact.right, compact.bottom)
        );
        assert_eq!(ui.motion.delay(ms(66)), None);
        ui.host.access.assert_focus(2)?;
        let reference = Frame {
            motion: &Motion::default(),
            scale: 1.0,
            ..frame(&ui)
        };
        assert!(raster(&frame(&ui))? == raster(&reference)?);
        assert!(!submit(&mut ui, 67)?);

        // 480 x 351 px at 125% DPI and 120% widget scale leaves a short
        // 320 x 234 layout. Text enlargement still gets measured separately.
        ui.monitor.work.left = ui.monitor.work.right - 480;
        ui.monitor.work.top = ui.monitor.work.bottom - 351;
        ui.display.text = 2.0;
        send(&mut ui, 68, resize(WidgetScale::Percent120));
        send(&mut ui, 68, Event::Focus(Command::Cost));
        assert!(submit(&mut ui, 68)?);
        assert_eq!(ui.bounds, ui.monitor.work);
        assert!(ui.layout.scrollable());
        assert_eq!(
            visible_command(&ui.layout, ui.state.focus),
            Some(Command::Cost)
        );
        ui.host.access.assert_focus(5)?;
        let offset = ui.layout.offset();
        ui.handle(window::Event::Pan(-30));
        assert_eq!(ui.layout.offset(), offset - 20.0);
        assert!(submit(&mut ui, 69)?);
        assert_eq!(
            visible_command(&ui.layout, Some(Command::Collapse)),
            Some(Command::Collapse)
        );
        Ok(())
    })
}

#[test]
#[ignore = "uses a private Windows desktop and native Direct2D bitmaps"]
fn animation_preferences_interrupt_only_effective_motion() -> Result<()> {
    use EffectMode::{Off, On, System};

    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let raster = Frame::rasterizer()?;
        let mut ui = widget(false, 96, true)?;
        let notify = |ui: &mut Ui, animations, contrast| {
            let display = Display {
                animations,
                contrast,
                ..ui.display
            };
            ui.update_display(display, false);
        };
        let settled = |ui: &mut Ui, t| -> Result<()> {
            assert_eq!(ui.motion.delay(ms(t)), None);
            assert!(submit(ui, t)?);
            assert_eq!(ui.motion.delay(ms(t)), None);
            let size = pixel_size(ui.layout.width, ui.layout.height, ui.scale());
            assert_eq!(ui.bounds, ui.monitor.place(&ui.state.prefs.anchor, size));
            let mut instant = Motion::default();
            instant.sample(ms(t), None, ui.hover, ui.pressed_button());
            let actual = frame(ui);
            let expected = Frame {
                motion: &instant,
                ..actual
            };
            assert!(raster(&actual)? == raster(&expected)?);
            assert!(!submit(ui, t + 1)?);
            Ok(())
        };

        let request = start(&mut ui, 0);
        observe(&mut ui, 1, request, quota(74));
        history(&mut ui, 2, 1000, 100);
        assert!(submit(&mut ui, 2)?);

        // Windows starts with animations off. An explicit On survives a
        // change to the Windows switch without dropping the current form.
        send(&mut ui, 3, Event::Command(Command::Animations(On)));
        send(&mut ui, 4, desktop_event(true));
        assert!(submit(&mut ui, 4)?);
        assert!(submit(&mut ui, 36)?);
        assert!(ui.motion.moving());
        notify(&mut ui, true, false);
        assert!(submit(&mut ui, 40)?);
        assert!(ui.motion.moving());
        assert!(ui.motion.delay(ms(40)).is_some());
        send(&mut ui, 41, Event::Command(Command::Animations(Off)));
        settled(&mut ui, 41)?;

        // Resuming cannot replay the interrupted expansion. Interrupt a
        // selector and pointer fade together before their next frame is due.
        send(&mut ui, 45, Event::Command(Command::Animations(System)));
        assert!(!submit(&mut ui, 45)?);
        ui.hover(Some(Command::Account));
        send(
            &mut ui,
            50,
            Event::Command(Command::Select(Period::SevenDays)),
        );
        assert!(submit(&mut ui, 50)?);
        assert!(submit(&mut ui, 66)?);
        assert!(ui.motion.delay(ms(66)).is_some());
        notify(&mut ui, false, false);
        settled(&mut ui, 67)?;
        notify(&mut ui, true, false);
        settled(&mut ui, 70)?;

        send(&mut ui, 75, Event::Command(Command::Animations(On)));
        send(&mut ui, 80, desktop_event(false));
        assert!(submit(&mut ui, 80)?);
        assert!(ui.motion.moving());
        notify(&mut ui, true, true);
        settled(&mut ui, 85)?;
        notify(&mut ui, true, false);
        settled(&mut ui, 90)
    })
}

#[test]
#[ignore = "uses a private Windows desktop and the native widget"]
fn transparency_repaints_in_place_during_refresh_and_in_details() -> Result<()> {
    use EffectMode::{Off, On, System};

    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let mut ui = widget(false, 120, true)?;
        let request = start(&mut ui, 0);
        history(&mut ui, 1, 1000, 100);
        let targets = |ui: &Ui| {
            ui.layout
                .targets
                .iter()
                .map(|t| (t.command, ui.layout.visible(t.bounds)))
                .collect::<Vec<_>>()
        };
        let cycle = |ui: &mut Ui, start| -> Result<()> {
            assert!(submit(ui, start)?);
            let bounds = ui.bounds;
            let hit_boxes = targets(ui);
            let focus = ui.submitted_focus;
            let anchor = ui.state.prefs.anchor.clone();
            for (step, mode) in [(1, On), (3, Off), (5, System)] {
                let t = start + step;
                let change = || Event::Command(Command::Transparency(mode));
                send(ui, t, change());
                assert!(submit(ui, t)?);
                assert_eq!(ui.bounds, bounds);
                assert_eq!(ui.state.prefs.anchor, anchor);
                assert_eq!(targets(ui), hit_boxes);
                assert_eq!(ui.submitted_focus, focus);
                assert_eq!(ui.motion.delay(ms(t)), None);
                send(ui, t + 1, change());
                assert!(!submit(ui, t + 1)?);
            }
            Ok(())
        };

        assert_eq!(ui.state.presentation().form, Form::Compact);
        cycle(&mut ui, 2)?;
        observe(&mut ui, 10, request, quota(74));
        send(&mut ui, 11, Event::Command(Command::Open));
        ui.set_keyboard_cues(true);
        cycle(&mut ui, 11)?;
        assert_eq!(ui.submitted_focus, Some(Command::Account));
        send(&mut ui, 20, Event::Command(Command::Account));
        cycle(&mut ui, 20)?;
        assert_eq!(ui.state.page, crate::app::Page::Account);
        Ok(())
    })
}

// Exercise the actual frame submitted by the input path. Forcing focus in a
// drawing fixture would miss a mouse activation that leaked a keyboard cue.
#[test]
#[ignore = "uses a private Windows desktop and native Direct2D bitmaps"]
fn tray_focus_frames() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let raster = Frame::rasterizer()?;
        let mut ui = Ui::new(Some(Sample::Standard), false)?;
        ui.monitor = ui.monitor.with_dpi(96);
        ui.display = Display {
            text: 1.0,
            contrast: false,
            always_show_focus: false,
            animations: false,
        };
        send(&mut ui, 0, desktop_event(true));
        ui.present()?;
        assert_eq!(ui.state.presentation().form, Form::Expanded);
        assert_eq!(ui.state.focus, None);
        assert_eq!(ui.submitted_focus, None);

        let open = |ui: &mut Ui, keyboard| -> Result<()> {
            let effect = ui.handle(window::Event::TrayOpen { keyboard });
            assert_eq!(effect, Effect::Activate);
            ui.present()?;
            assert_eq!(ui.state.focus, Some(Command::Account));
            ui.host.access.assert_focus(2)?;
            Ok(())
        };
        open(&mut ui, false)?;
        let mouse = raster(&frame(&ui))?;
        open(&mut ui, true)?;
        let keyboard = raster(&frame(&ui))?;
        assert_eq!(mouse.len(), keyboard.len());

        let width = frame(&ui).size.0 as usize;
        let pixel = |x: usize, y: usize| {
            let i = (width * y + x) * 3;
            i..i + 3
        };
        // The Account face starts at x=20. Check both edges of the 2 DIP
        // stroke and the gap, independently of the logo's glyphs.
        let blue = [0xc5, 0xdc, 0xff];
        for x in 15..20 {
            assert_ne!(mouse[pixel(x, 38)], blue);
            assert_eq!(keyboard[pixel(x, 38)] == blue, (16..18).contains(&x));
        }
        assert_eq!(mouse[64 * width * 3..], keyboard[64 * width * 3..]);
        let fill = |period| {
            let target = ui
                .layout
                .targets
                .iter()
                .find(|t| t.command == Some(Command::Select(period)))
                .unwrap();
            let b = ui.layout.visible(target.bounds).unwrap();
            mouse[pixel((b.x + 10.0) as usize, (b.y + b.h / 2.0) as usize).start]
        };
        assert!(fill(Period::Today) > fill(Period::SevenDays));

        open(&mut ui, false)?;
        assert!(raster(&frame(&ui))? == mouse);
        ui.display.always_show_focus = true;
        open(&mut ui, false)?;
        assert!(raster(&frame(&ui))? == keyboard);
        ui.display.always_show_focus = false;
        ui.display.contrast = true;
        ui.available = (0.0, 0.0);
        open(&mut ui, false)?;
        assert_eq!(ui.submitted_focus, Some(Command::Account));
        Ok(())
    })
}

// A value-only update must leave every pixel outside the affected group alone.
// Render the submitted inputs to isolated bitmaps, never read desktop pixels.
#[test]
#[ignore = "uses a private Windows desktop and native Direct2D bitmaps"]
fn settled_replies() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let raster = Frame::rasterizer()?;
        for expanded in [false, true] {
            let mut ui = widget(expanded, 96, true)?;
            assert!(submit(&mut ui, 0)?);
            assert!(ui.view.as_ref().unwrap().limits.is_empty());
            let request = start(&mut ui, 1);
            assert!(!submit(&mut ui, 1)?);
            observe(&mut ui, 10, request, quota(9));
            assert!(submit(&mut ui, 10)?);
            assert!(ui.view.as_ref().unwrap().usage.is_none());
            history(&mut ui, 12, 999, 99_999);
            assert!(submit(&mut ui, 12)?);
            if expanded {
                send(&mut ui, 13, Event::Command(Command::Open));
            } else {
                ui.hover(Some(Command::Open));
            }
            assert!(submit(&mut ui, 13)?);
            let mut pixels = raster(&frame(&ui))?;
            let settled = ui.bounds;
            let focus = ui.state.focus;
            let mut check = |ui: &mut Ui, t, area: Option<[i32; 4]>| -> Result<()> {
                assert_eq!(submit(ui, t)?, area.is_some(), "submission at {t} ms");
                assert_eq!(ui.bounds, settled);
                assert_eq!(ui.state.focus, focus);
                assert_eq!(ui.submitted_focus, None, "refresh exposed a cue at {t} ms");
                let current = frame(ui);
                let next = raster(&current)?;
                assert!(next.iter().any(|&v| v > 200));
                assert_eq!(next.len(), pixels.len());
                let mut changed = 0;
                for (i, (&a, &b)) in pixels.iter().zip(&next).enumerate() {
                    if a == b {
                        continue;
                    }
                    let pixel = (i / 3) as i32;
                    let x = pixel % current.size.0;
                    let y = pixel / current.size.0;
                    let [left, top, right, bottom] = area.expect("unexpected redraw");
                    assert!(
                        (left..right).contains(&x) && (top..bottom).contains(&y),
                        "unrelated pixel at {x},{y} changed at {t} ms"
                    );
                    changed += 1;
                }
                assert_eq!(changed > 0, area.is_some());
                pixels = next;
                Ok(())
            };

            history(&mut ui, 14, 999, 99_999);
            check(&mut ui, 14, None)?;
            send(&mut ui, 1000, Event::Tick);
            check(&mut ui, 1000, expanded.then_some([138, 104, 350, 140]))?;
            assert_eq!(ui.view.as_ref().unwrap().limits[0].reset, "Resets in 9m");
            let request = start(&mut ui, 5100);
            check(&mut ui, 5100, None)?;
            observe(&mut ui, 6500, request, quota(9));
            check(&mut ui, 6500, None)?;

            let request = start(&mut ui, 10100);
            observe(&mut ui, 10300, request, quota(10));
            let meter = if expanded {
                [20, 72, 132, 160]
            } else {
                [70, 10, 148, 50]
            };
            check(&mut ui, 10300, Some(meter))?;
            let values = if expanded {
                [20, 345, 352, 385]
            } else {
                [240, 28, 330, 50]
            };
            history(&mut ui, 10302, 1000, 100_000);
            check(&mut ui, 10302, Some(values))?;
            assert_eq!(totals(&ui), ("1K", "≈ $1,000.00"));
            history(&mut ui, 10303, 1001, 100_000);
            check(&mut ui, 10303, None)?;
            if expanded {
                assert!(
                    ui.layout
                        .targets
                        .iter()
                        .any(|t| t.name.contains("1,001 tokens"))
                );
            }

            ui.display.animations = true;
            for i in 0..4 {
                history(&mut ui, 10304 + i, 1010 + i * 10, 100_001 + i as u128);
                check(&mut ui, 10304 + i, Some(values))?;
            }
            let request = start(&mut ui, 60900);
            observe(&mut ui, 61000, request, quota(11));
            history(&mut ui, 61000, 2000, 100_500);
            send(&mut ui, 61000, Event::Tick);
            assert!(submit(&mut ui, 61000)?);
            assert_eq!(ui.bounds, settled);
            assert_eq!(ui.state.focus, focus);
            let view = ui.view.as_ref().unwrap();
            assert_eq!(view.limits[0].remaining, Some(11));
            assert_eq!(view.limits[0].reset, "Resets in 8m");
            assert_eq!(totals(&ui), ("2K", "≈ $1,005.00"));
        }
        Ok(())
    })
}

#[test]
#[ignore = "uses a private Windows desktop with simulated source invalidations"]
fn invalidated_replies() -> Result<()> {
    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let mut ui = widget(true, 144, true)?;
        let request = start(&mut ui, 0);
        observe(&mut ui, 1, request, quota(9));
        history(&mut ui, 2, 1000, 100_000);
        assert!(submit(&mut ui, 2)?);

        ui.display.animations = true;
        send(
            &mut ui,
            10,
            Event::Command(Command::Select(Period::SevenDays)),
        );
        assert!(submit(&mut ui, 10)?);
        assert_eq!(totals(&ui), ("11K", "≈ $1,200.00"));
        history(&mut ui, 42, 2000, 100_100);
        assert!(submit(&mut ui, 42)?);
        assert_eq!(totals(&ui), ("12K", "≈ $1,201.00"));
        assert!(ui.motion.delay(ms(42)).is_some());

        let request = start(&mut ui, 600_000);
        assert!(submit(&mut ui, 600_000)?);
        let view = ui.view.as_ref().unwrap();
        assert!(view.stale);
        assert_eq!(view.limits[0].reset, "Checking reset…");
        let mut failed = quota(90);
        failed.limits = Err(Failure::Transport);
        observe(&mut ui, 600_010, request, failed.clone());
        assert!(submit(&mut ui, 600_010)?);
        let view = ui.view.as_ref().unwrap();
        assert!(view.stale);
        assert_eq!(view.limits[0].reset, "Reset unconfirmed");
        assert_eq!(view.limits[0].remaining, Some(9));

        let request = start(&mut ui, 606_000);
        submit(&mut ui, 606_000)?;
        send(&mut ui, 606_010, desktop_event(false));
        assert!(submit(&mut ui, 606_010)?);
        assert!(ui.motion.moving());
        failed.identity.workspace = Some("replacement".into());
        observe(&mut ui, 606_030, request, failed);
        assert!(submit(&mut ui, 606_030)?);
        assert!(!ui.motion.moving());
        assert_eq!(ui.motion.delay(ms(606_030)), None);
        let view = ui.view.as_ref().unwrap();
        assert!(view.limits.is_empty() && view.usage.is_some());

        send(&mut ui, 606_040, Event::Command(Command::Disconnect));
        submit(&mut ui, 606_040)?;
        assert!(ui.view.as_ref().unwrap().usage.is_some());
        send(&mut ui, 86_400_000, Event::Tick);
        assert!(submit(&mut ui, 86_400_000)?);
        assert!(ui.view.as_ref().unwrap().usage.is_none());

        send(&mut ui, 86_400_001, desktop_event(true));
        assert!(submit(&mut ui, 86_400_001)?);
        assert!(ui.motion.moving());
        send(
            &mut ui,
            86_400_002,
            Event::Desktop {
                observation: Desktop {
                    fullscreen: true,
                    ..Default::default()
                },
                external_change: true,
            },
        );
        assert!(!ui.present_at(|| ms(86_400_002))?);
        assert!(ui.view.is_none() && !ui.motion.moving());
        assert_eq!(ui.motion.delay(ms(86_400_002)), None);
        Ok(())
    })
}

#[derive(Clone, Copy, Debug)]
enum Reply {
    History,
    Countdown,
    Quota,
    Identical,
    Together,
}

// Compare each submission with an uninterrupted transition built from the
// current facts. This catches stale outgoing labels as well as geometry snaps.
#[test]
#[ignore = "uses a private Windows desktop and native Direct2D bitmaps"]
fn moving_replies() -> Result<()> {
    use Reply::*;

    desktop::create(|_| {
        let _dispatcher = Dispatcher::new()?;
        let raster = Frame::rasterizer()?;
        let mut text = Text::new()?;
        for (reply, at, expanding, reverse) in [
            (History, 0, true, false),
            (History, 32, true, false),
            (Countdown, 80, true, false),
            (Quota, 112, true, false),
            (Identical, 48, true, false),
            (Together, 128, true, true),
            (Together, 32, true, true),
            (Together, 32, false, false),
            (History, 112, false, false),
        ] {
            let dpi = if at == 0 { 192 } else { 120 };
            let mut ui = widget(!expanding, dpi, !expanding)?;
            let request = start(&mut ui, 0);
            observe(&mut ui, 12, request, quota(9));
            history(&mut ui, 16, 999, 99_999);
            assert!(submit(&mut ui, 16)?);
            let request = start(&mut ui, 60000);
            submit(&mut ui, 60000)?;
            ui.display.animations = true;
            let start = match reply {
                Countdown | Together => 61000 - at,
                _ => 60200,
            };
            if at == 0 {
                // A menu can release its hold in the same turn as a worker reply.
                send(&mut ui, start, Event::Hold(true));
                send(&mut ui, start, desktop_event(expanding));
                assert!(!submit(&mut ui, start)?);
                send(&mut ui, start, Event::Hold(false));
            } else {
                send(&mut ui, start, desktop_event(expanding));
            }
            let corner = (!expanding, !expanding);
            let mut offset = 0;
            let mut frames = 0;
            let mut delivered = false;
            loop {
                let t = start + offset;
                if offset == at {
                    delivered = true;
                    if matches!(reply, Quota | Identical | Together) {
                        let n = if matches!(reply, Identical) { 9 } else { 10 };
                        observe(&mut ui, t, request, quota(n));
                    }
                    if matches!(reply, History | Together) {
                        history(&mut ui, t, 1000, 100_000);
                    }
                    if matches!(reply, Countdown | Together) {
                        send(&mut ui, t, Event::Tick);
                    }
                }
                if reverse && offset == 128 {
                    send(&mut ui, t, desktop_event(false));
                }

                let mut view = View::new(&ui.state);
                let mut measure = |form| {
                    view.form = form;
                    Layout::measure(&view, &mut text)
                };
                let (from, to) = if expanding {
                    (Form::Compact, Form::Expanded)
                } else {
                    (Form::Expanded, Form::Compact)
                };
                let mut destination = measure(to)?;
                let mut control = Motion::default();
                control.change_form(ms(0), measure(from)?, &destination, expanding, corner);
                if reverse && offset >= 128 {
                    control.sample(ms(112), Some(ui.frame_interval), None, None);
                    let back = measure(from)?;
                    control.change_form(ms(128), destination, &back, false, corner);
                    destination = back;
                }
                control.sample(ms(offset), Some(ui.frame_interval), None, None);
                let shape = control.shape(&destination);
                let size = pixel_size(shape.width, shape.height, ui.scale());
                let bounds = ui.monitor.place(&ui.state.prefs.anchor, size);
                assert!(submit(&mut ui, t)?);
                assert_eq!(ui.bounds, bounds, "{reply:?} at {offset} ms");
                assert_eq!(ui.motion.delay(ms(t)), control.delay(ms(offset)));
                let current = frame(&ui);
                let reference = Frame {
                    motion: &control,
                    layout: &destination,
                    ..current
                };
                let pixels = raster(&current)?;
                assert!(pixels.iter().any(|&v| v > 30));
                assert!(pixels == raster(&reference)?, "{reply:?} at {offset} ms");
                frames += 1;
                let Some(delay) = control.delay(ms(offset)) else {
                    break;
                };
                offset += delay.as_nanos().div_ceil(1_000_000) as u64;
            }
            assert!(delivered);
            eprintln!(
                "{reply:?} at {at} ms, expanding={expanding}, reverse={reverse}: \
                {frames} frames, settled at {offset} ms"
            );
            assert!(!submit(&mut ui, start + offset + 1)?);
        }
        Ok(())
    })
}

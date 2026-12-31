//! Exercise actual DirectWrite ink bounds and the same measured targets
//! consumed by input, focus navigation and the automation provider.

use super::{Box2, Command, Layout, Paint, Symbol, Text, View};
use crate::app::view::{Block, Sample};
use crate::app::{AppState, Event};
use crate::domain::period::Period;

fn overlaps(a: Box2, b: Box2) -> bool {
    a.x < b.x + b.w - 0.01
        && b.x < a.x + a.w - 0.01
        && a.y < b.y + b.h - 0.01
        && b.y < a.y + a.h - 0.01
}

fn check_bounds(layout: &Layout) {
    let mut ink = Vec::new();
    for element in &layout.elements {
        let b = element.bounds;
        assert!(
            b.x >= -0.01 && b.x + b.w <= layout.width + 0.01,
            "{b:?} in {}",
            layout.width
        );
        assert!(
            b.y >= -0.01 && b.y + b.h <= layout.height + 0.01,
            "{b:?} in {}",
            layout.height
        );
        let Paint::Text(label, _) = &element.paint else {
            continue;
        };

        // SAFETY: Each measured label owns the layout through these synchronous calls.
        let bounds = unsafe {
            let metrics = label.layout.GetOverhangMetrics().unwrap();
            Box2::new(
                b.x - metrics.left,
                b.y - metrics.top,
                label.layout.GetMaxWidth() + metrics.left + metrics.right,
                label.layout.GetMaxHeight() + metrics.top + metrics.bottom,
            )
        };
        assert!(
            bounds.x >= 0.0 && bounds.x + bounds.w <= layout.width,
            "{bounds:?}"
        );
        assert!(
            bounds.y >= 0.0 && bounds.y + bounds.h <= layout.height,
            "{bounds:?}"
        );
        for &previous in &ink {
            assert!(!overlaps(bounds, previous), "{previous:?} and {bounds:?}");
        }
        ink.push(bounds);
    }

    for (index, target) in layout.targets.iter().enumerate() {
        let b = target.bounds;
        assert!(b.x >= 0.0 && b.x + b.w <= layout.width + 0.01);
        assert!(b.y >= 0.0 && b.y + b.h <= layout.height + 0.01);
        for previous in &layout.targets[..index] {
            assert!(
                !overlaps(b, previous.bounds),
                "{b:?} and {:?}",
                previous.bounds
            );
            if let Some(command) = target.command {
                assert_ne!(previous.command, Some(command));
            }
        }
    }
}

fn check_navigation(layout: &mut Layout, height: f32) {
    layout.fit(height, 0.0, None);
    assert!(layout.height <= height);
    for command in layout.tabs.clone() {
        let target = layout
            .targets
            .iter()
            .find(|t| t.command == Some(command))
            .unwrap()
            .bounds;

        layout.scroll(layout.reveal_offset(target) - layout.offset());

        let b = layout.visible(target).unwrap();
        let mid = ((b.x + b.w / 2.0) as i32, (b.y + b.h / 2.0) as i32);
        assert_eq!(
            layout.hit(mid, 1.0).and_then(|hit| hit.command),
            Some(command)
        );
        if let Some((_, height)) = layout.viewport()
            && target.h <= height
        {
            assert!((b.h - target.h).abs() < 0.01);
        }
    }
}

#[test]
fn compact_api_only_changes_the_visible_capsule() {
    let mut text = Text::new().unwrap();
    for kind in [Sample::Standard, Sample::Weekly, Sample::Partial] {
        let mut state = AppState::new(Some(kind), false);
        let limits = View::new(&state);
        let short = Layout::measure(&limits, &mut text).unwrap();
        let usage = limits.usage.as_ref().unwrap();
        let value = if usage.partial {
            "Partial"
        } else {
            &usage.cost
        };
        let amount = text.measure(value, super::Style::Button, None).unwrap();
        let period = text
            .measure(limits.period.caption(), super::Style::Caption, None)
            .unwrap();
        let contains = |layout: &Layout, label: &super::Label| {
            layout
                .elements
                .iter()
                .any(|e| matches!(&e.paint, Paint::Text(t, _) if t.layout == label.layout))
        };
        assert!(!contains(&short, &amount) && !contains(&short, &period));
        assert!(
            short
                .elements
                .iter()
                .any(|e| matches!(e.paint, Paint::Symbol(Symbol::Blossom)))
        );
        assert_eq!(
            short
                .elements
                .iter()
                .filter(|e| matches!(e.paint, Paint::Ring(_)))
                .count(),
            limits.limits.len()
        );
        check_bounds(&short);

        state.update(Event::Command(Command::CompactApi), &[]);
        let full = View::new(&state);
        let wide = Layout::measure(&full, &mut text).unwrap();
        assert!(contains(&wide, &amount) && contains(&wide, &period));
        assert!(wide.width > short.width);
        assert_eq!(limits.description(), full.description());
        assert_eq!(limits.tray_summary(), full.tray_summary());
        check_bounds(&wide);
    }
}

#[test]
fn scaled_capsules_preserve_both_rings_and_the_open_action() {
    let mut text = Text::new().unwrap();
    let mut view = View::new(&AppState::new(Some(Sample::Full), false));
    view.compact_api = true;
    for fallback in [false, true] {
        if fallback {
            text.use_fallback();
        }
        for scale in [1.0, 1.25, 1.5, 2.0, 2.25] {
            for width in [320.0, 376.0, 540.0, 1920.0] {
                for period in Period::ALL {
                    view.period = period;
                    for logo in [false, true] {
                        let mut layout =
                            Layout::measure_in(&view, &mut text, (width, 188.0), scale, logo)
                                .unwrap();

                        assert!(layout.width <= width);
                        assert_eq!(layout.tabs, [Command::Open]);
                        assert_eq!(layout.radius, layout.height / 2.0);
                        let rings = layout
                            .elements
                            .iter()
                            .filter(|e| matches!(&e.paint, Paint::Ring(m) if m.percent == 100))
                            .count();
                        assert_eq!(rings, 2, "{width} {scale} {fallback} {period:?}");
                        check_bounds(&layout);
                        check_navigation(&mut layout, 188.0);
                    }
                }
            }
        }
    }
}

#[test]
fn narrow_capsules_trim_only_the_source_and_keep_the_complete_selection() {
    let mut text = Text::new().unwrap();
    let mut state = AppState::new(Some(Sample::Full), false);
    state.update(Event::Command(Command::Select(Period::ThisMonth)), &[]);
    let mut view = View::new(&state);
    view.sample = false;
    let name = "Northwest Engineering · Limited preview · 資料";
    view.bucket = Some((1, name.into()));
    view.compact_api = true;
    let cost = &view.usage.as_ref().unwrap().cost;
    for fallback in [false, true] {
        if fallback {
            text.use_fallback();
        }
        for scale in [1.0, 1.25, 1.5, 2.0, 2.25] {
            for width in [320.0, 376.0, 540.0, 1920.0] {
                let layout =
                    Layout::measure_in(&view, &mut text, (width, 188.0), scale, false).unwrap();
                let amount = text.measure(cost, super::Style::Button, None).unwrap();

                let rings = layout
                    .elements
                    .iter()
                    .filter(|e| matches!(&e.paint, Paint::Ring(m) if m.percent == 100))
                    .count();
                assert_eq!(rings, 2, "{width} {scale} {fallback}");
                assert!(layout.elements.iter().any(
                    |e| matches!(&e.paint, Paint::Text(label, _) if label.layout == amount.layout)
                ));
                assert!(layout.targets[0].name.contains(name));
                assert!(layout.targets[0].name.contains(cost));
                check_bounds(&layout);
            }
        }
    }
}

#[test]
fn limits_only_reflow_keeps_the_second_ring_and_the_selected_bucket() {
    let mut text = Text::new().unwrap();
    let mut view = View::new(&AppState::new(Some(Sample::Full), false));
    view.sample = false;
    let name = "Northwest Engineering · Limited preview · 資料";
    view.bucket = Some((1, name.into()));
    let layout = Layout::measure_in(&view, &mut text, (320.0, 188.0), 2.25, false).unwrap();
    assert_eq!(
        layout
            .elements
            .iter()
            .filter(|e| matches!(e.paint, Paint::Ring(_)))
            .count(),
        2
    );
    assert!(layout.targets[0].name.contains(name));
    check_bounds(&layout);
}

#[test]
fn both_period_orientations_paint_the_selection_before_every_period_label() {
    let mut text = Text::new().unwrap();
    let mut state = AppState::new(Some(Sample::Standard), false);
    state.update(Event::Command(Command::Open), &[]);
    for (width, scale, stacked) in [(376.0, 1.0, false), (320.0, 2.0, true)] {
        for period in Period::ALL {
            state.update(Event::Command(Command::Select(period)), &[]);
            let view = View::new(&state);

            let mut layout =
                Layout::measure_in(&view, &mut text, (width, 188.0), scale, false).unwrap();

            let selector = layout
                .elements
                .iter()
                .position(|e| matches!(e.paint, Paint::Selector))
                .unwrap();
            let thumb = layout
                .elements
                .iter()
                .position(|e| matches!(e.paint, Paint::Period(p) if p == period))
                .unwrap();
            assert_eq!(thumb - selector, if stacked { 3 } else { 1 });
            assert!(
                layout.elements[thumb + 1..thumb + 4]
                    .iter()
                    .all(|e| matches!(e.paint, Paint::Text(..)))
            );
            assert_eq!(
                layout
                    .tabs
                    .iter()
                    .filter(|c| matches!(c, Command::Select(_)))
                    .count(),
                1
            );
            assert!(layout.tabs.contains(&Command::Select(period)));
            check_navigation(&mut layout, 188.0);
        }
    }
}

#[test]
fn independent_text_size_reflows_meters_and_keeps_navigation_reachable() {
    let mut text = Text::new().unwrap();
    for fallback in [false, true] {
        if fallback {
            text.use_fallback();
        }
        for scale in [1.0, 1.25, 1.5, 2.0, 2.25] {
            // The narrowest case is a 320 DIP work area at 120% widget scale.
            for width in [320.0 / 1.2, 320.0, 376.0, 540.0, 1920.0] {
                for sample in [
                    Sample::Standard,
                    Sample::Weekly,
                    Sample::Full,
                    Sample::Stale,
                ] {
                    let mut state = AppState::new(Some(sample), false);
                    state.update(Event::Command(Command::Open), &[]);
                    let mut view = View::new(&state);
                    view.limits[0].remaining = Some(100);
                    for logo in [false, true] {
                        let mut layout =
                            Layout::measure_in(&view, &mut text, (width, 188.0), scale, logo)
                                .unwrap_or_else(|e| {
                                    panic!("{width} {scale} {} rows {logo}: {e}", view.limits.len())
                                });

                        assert!(layout.width <= width);
                        assert_eq!(
                            layout
                                .elements
                                .iter()
                                .any(|e| matches!(e.paint, Paint::Symbol(Symbol::Lockup))),
                            logo
                        );
                        let collapse = layout
                            .targets
                            .iter()
                            .find(|t| t.command == Some(Command::Collapse))
                            .unwrap();
                        assert_eq!(collapse.bounds.w, 36.0);
                        assert_eq!(collapse.bounds.h, 36.0);
                        check_bounds(&layout);
                        check_navigation(&mut layout, 188.0);
                    }
                }
            }
        }
    }
}

#[test]
fn large_amounts_and_long_descriptions_keep_complete_accessible_names() {
    let mut text = Text::new().unwrap();
    let mut state = AppState::new(Some(Sample::Weekly), false);
    state.update(Event::Command(Command::Open), &[]);
    let mut view = View::new(&state);
    let extreme = "≈ $340,282,366,920,938,463,463,374,607.43";
    let source = "Illustrative service with a long quota bucket and a long English description";
    view.usage.as_mut().unwrap().cost = extreme.into();
    view.usage.as_mut().unwrap().tokens = "18,446,744.07T".into();
    view.bucket = Some((1, source.into()));
    view.limits[0].label = "18446744073709551615-minute limit".into();
    view.limits[0].reset = "Last updated Dec 28, 2026 · 10:34 PM UTC".into();

    let mut layout = Layout::measure_in(&view, &mut text, (320.0, 234.0), 2.0, false).unwrap();

    assert!(
        layout
            .targets
            .iter()
            .any(|t| t.name.contains(extreme.trim_start_matches("≈ $")))
    );
    assert!(layout.targets.iter().any(|t| t.name.contains(source)));
    check_bounds(&layout);
    check_navigation(&mut layout, 234.0);

    state.update(Event::Command(Command::Cost), &[]);
    let mut details = View::new(&state);
    details
        .details
        .push(Block::Pair("Amount".into(), extreme.into()));
    details.details.push(Block::Text(format!(
        r"C:\Users\Example\{}\資料",
        "subfolder".repeat(18)
    )));
    details
        .details
        .push(Block::Button(Command::Refresh, source.into()));

    let mut layout = Layout::measure_in(&details, &mut text, (320.0, 234.0), 2.0, false).unwrap();

    assert!(layout.targets.iter().any(|t| t.name.contains(extreme)));
    check_bounds(&layout);
    check_navigation(&mut layout, 234.0);
}

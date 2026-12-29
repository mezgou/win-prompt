use super::*;
use crate::render::layout::Element;

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

fn form(compact: bool) -> Layout {
    let mut layout = Layout::default();
    (layout.width, layout.height, layout.radius) = if compact {
        (368.0, 60.0, 30.0)
    } else {
        (376.0, 400.0, 36.0)
    };
    layout
}

#[test]
fn the_clip_grows_inward_without_scaling_either_layout() {
    let next = form(false);
    let mut motion = Motion::default();
    motion.change_form(ms(0), form(true), &next, true, (true, true));
    let mut sample = |t| {
        motion.sample(ms(t), true, None, None);
        let shape = motion.shape(&next);
        let (layout, alpha, (x, y)) = motion.content(&next);
        assert_eq!(
            (x, y),
            (shape.width - layout.width, shape.height - layout.height)
        );
        assert_eq!(motion.surface((368, 60), 1.25), (470, 500));
        (shape, layout.height, alpha)
    };

    let (shape, h, opacity) = sample(44);
    assert!((shape.height - 230.0).abs() < 0.01);
    assert!((shape.radius - 33.0).abs() < 0.01);
    assert_eq!(h, 60.0);
    assert!((opacity - 16.0 / 60.0).abs() < 0.0001);
    assert!(sample(60).2 < 0.0001);
    let (_, h, opacity) = sample(120);
    assert_eq!(h, 400.0);
    assert!((opacity - 0.5).abs() < 0.0001);
    assert_eq!(sample(180).2, 1.0);

    motion.sample(ms(220), true, None, None);
    assert_eq!(motion.shape(&next).height, 400.0);
    assert_eq!(motion.delay(ms(220)), None);
    assert!(!motion.moving());
}

#[test]
fn a_reflow_uses_the_remaining_curve_without_restarting_the_fade() {
    let mut next = form(false);
    let mut motion = Motion::default();
    motion.change_form(ms(0), form(true), &next, true, (true, true));
    motion.sample(ms(44), true, None, None);
    let before = motion.shape(&next);

    // A longer amount can stack the footer while the capsule is still visible.
    next.height += 68.0;
    let outgoing = motion.refresh_form(ms(44), &next).unwrap();
    outgoing.width += 10.0;
    assert_eq!(motion.shape(&next), before);
    assert_eq!(motion.content(&next).0.width, 378.0);
    motion.sample(ms(120), true, None, None);
    let height = motion.shape(&next).height;
    assert!(height > before.height && height < next.height);
    assert!((motion.content(&next).1 - 0.5).abs() < 0.0001);

    // Another measurement after the old form is gone must not bring it back.
    next.height -= 20.0;
    assert!(motion.refresh_form(ms(120), &next).is_none());
    assert_eq!(motion.shape(&next).height, height);
    motion.sample(ms(219), true, None, None);
    assert_eq!(motion.delay(ms(219)), Some(ms(1)));
    motion.sample(ms(220), true, None, None);
    assert_eq!(motion.shape(&next).height, next.height);
    assert_eq!(motion.delay(ms(220)), None);
}

#[test]
fn collapse_has_a_gap_between_fades_and_stops_when_motion_is_disabled() {
    let next = form(true);
    let mut motion = Motion::default();
    motion.change_form(ms(0), form(false), &next, false, (false, false));
    motion.sample(ms(63), true, None, None);
    assert!((motion.shape(&next).height - 230.0).abs() < 0.01);
    let (_, opacity, offset) = motion.content(&next);
    assert_eq!(opacity, 0.0);
    assert_eq!(offset, (0.0, 0.0));

    motion.sample(ms(135), true, None, None);
    assert!((motion.content(&next).1 - 0.5).abs() < 0.0001);
    motion.sample(ms(136), false, None, None);
    assert_eq!(motion.shape(&next).height, 60.0);
    assert_eq!(motion.surface((368, 60), 1.0), (368, 60));
    assert_eq!(motion.delay(ms(136)), None);
}

#[test]
fn reversal_reuses_the_presented_shape_and_opacity_even_after_a_delay() {
    for time in [20, 44, 80, 120, 200] {
        let compact = form(true);
        let expanded = form(false);
        let mut motion = Motion::default();
        motion.change_form(ms(0), form(true), &expanded, true, (false, true));
        motion.sample(ms(time), true, None, None);
        let before = motion.shape(&expanded);
        let (layout, alpha, offset) = motion.content(&expanded);
        let height = layout.height;

        motion.change_form(ms(240), expanded, &compact, false, (false, true));
        motion.sample(ms(240), true, None, None);
        assert_eq!(motion.shape(&compact), before);
        let (layout, next_alpha, next_offset) = motion.content(&compact);
        assert_eq!((next_alpha, next_offset), (alpha, offset));
        assert_eq!(layout.height, height);

        let distance = (before.height - 60.0) / 340.0;
        let done = ms(240) + ms(180).mul_f32(distance) + ms(1);
        motion.sample(done, true, None, None);
        assert_eq!(motion.delay(done), None);
        assert_eq!(motion.shape(&compact).height, 60.0);
    }
}

fn segment(x: f32, y: f32) -> Layout {
    let mut layout = Layout::default();
    layout.elements.push(Element {
        paint: Paint::Period,
        bounds: Box2::new(x, y, 106.0, 32.0),
    });
    layout
}

#[test]
fn time_is_the_x_axis_of_the_easing_curve() {
    for (x1, x2, midpoint) in [(0.2, 0.0, 0.2), (0.4, 0.2, 0.35)] {
        assert_eq!(ease(0.0, x1, x2), 0.0);
        assert!((ease(midpoint, x1, x2) - 0.5).abs() < 0.0001);
        assert_eq!(ease(1.0, x1, x2), 1.0);
    }
}

#[test]
fn a_new_period_continues_from_the_displayed_position_then_stops() {
    let a = segment(20.0, 0.0);
    let b = segment(120.0, 0.0);
    let c = segment(20.0, 80.0);
    let mut motion = Motion::default();
    motion.select(ms(0), &a, &b);
    motion.sample(ms(28), true, None, None);
    let before = motion.period(selector(&b).unwrap());
    assert!((before.x - 70.0).abs() < 0.01);
    assert_eq!(motion.delay(ms(28)), Some(STEP));

    motion.select(ms(28), &b, &c);
    assert_eq!(motion.period(selector(&c).unwrap()), before);
    motion.sample(ms(165), true, None, None);
    assert_eq!(motion.delay(ms(165)), Some(ms(3)));
    motion.sample(ms(168), true, None, None);
    assert_eq!(motion.period(selector(&c).unwrap()), selector(&c).unwrap());
    assert_eq!(motion.delay(ms(168)), None);
}

#[test]
fn a_press_can_interrupt_hover_and_reduced_motion_finishes_immediately() {
    let mut motion = Motion::default();
    let button = Some(Command::Account);
    motion.sample(ms(0), true, button, None);
    motion.sample(ms(40), true, button, button);
    assert_eq!(motion.highlight(Command::Account), 0.0275);
    motion.sample(ms(120), true, button, button);
    assert_eq!(motion.highlight(Command::Account), 0.12);
    assert_eq!(motion.delay(ms(120)), None);

    motion.select(ms(120), &segment(0.0, 0.0), &segment(100.0, 0.0));
    motion.sample(ms(125), true, None, None);
    assert!(motion.delay(ms(125)).is_some());
    motion.sample(ms(126), false, None, None);
    assert_eq!(motion.highlight(Command::Account), 0.0);
    assert!(motion.period.is_none());
    assert_eq!(motion.delay(ms(126)), None);
}

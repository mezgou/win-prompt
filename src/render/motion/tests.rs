use super::*;
use crate::domain::period::Period;
use crate::render::layout::Element;

const FRAME: Option<Duration> = Some(Duration::from_millis(16));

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
        motion.sample(ms(t), FRAME, None, None);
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

    motion.sample(ms(220), FRAME, None, None);
    assert_eq!(motion.shape(&next).height, 400.0);
    assert_eq!(motion.delay(ms(220)), None);
    assert!(!motion.moving());
}

#[test]
fn a_reflow_uses_the_remaining_curve_without_restarting_the_fade() {
    let mut next = form(false);
    let mut motion = Motion::default();
    motion.change_form(ms(0), form(true), &next, true, (true, true));
    motion.sample(ms(44), FRAME, None, None);
    let before = motion.shape(&next);

    // A longer amount can stack the footer while the capsule is still visible.
    next.height += 68.0;
    let outgoing = motion.refresh_form(ms(44), &next).unwrap();
    outgoing.width += 10.0;
    assert_eq!(motion.shape(&next), before);
    assert_eq!(motion.content(&next).0.width, 378.0);
    motion.sample(ms(120), FRAME, None, None);
    let height = motion.shape(&next).height;
    assert!(height > before.height && height < next.height);
    assert!((motion.content(&next).1 - 0.5).abs() < 0.0001);

    // Another measurement after the old form is gone must not bring it back.
    next.height -= 20.0;
    assert!(motion.refresh_form(ms(120), &next).is_none());
    assert_eq!(motion.shape(&next).height, height);
    motion.sample(ms(219), FRAME, None, None);
    assert_eq!(motion.delay(ms(219)), Some(ms(1)));
    motion.sample(ms(220), FRAME, None, None);
    assert_eq!(motion.shape(&next).height, next.height);
    assert_eq!(motion.delay(ms(220)), None);
}

#[test]
fn collapse_has_a_gap_between_fades_and_stops_when_motion_is_disabled() {
    let next = form(true);
    let mut motion = Motion::default();
    motion.change_form(ms(0), form(false), &next, false, (false, false));
    motion.sample(ms(63), FRAME, None, None);
    assert!((motion.shape(&next).height - 230.0).abs() < 0.01);
    let (_, opacity, offset) = motion.content(&next);
    assert_eq!(opacity, 0.0);
    assert_eq!(offset, (0.0, 0.0));

    motion.sample(ms(135), FRAME, None, None);
    assert!((motion.content(&next).1 - 0.5).abs() < 0.0001);
    motion.sample(ms(136), None, None, None);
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
        motion.sample(ms(time), FRAME, None, None);
        let before = motion.shape(&expanded);
        let (layout, alpha, offset) = motion.content(&expanded);
        let height = layout.height;

        motion.change_form(ms(240), expanded, &compact, false, (false, true));
        motion.sample(ms(240), FRAME, None, None);
        assert_eq!(motion.shape(&compact), before);
        let (layout, next_alpha, next_offset) = motion.content(&compact);
        assert_eq!((next_alpha, next_offset), (alpha, offset));
        assert_eq!(layout.height, height);

        let distance = (before.height - 60.0) / 340.0;
        let done = ms(240) + ms(180).mul_f32(distance) + ms(1);
        motion.sample(done, FRAME, None, None);
        assert_eq!(motion.delay(done), None);
        assert_eq!(motion.shape(&compact).height, 60.0);
    }
}

// Relative sleeps used to accumulate wake lateness and skip most refreshes
// on fast displays. A missed slot must neither shift the grid nor cause a burst.
#[test]
fn late_frames_rejoin_the_display_cadence_and_stop_at_the_endpoint() {
    for hz in [60, 120, 144] {
        let frame = Duration::from_secs_f64(1.0 / f64::from(hz));
        let start = ms(37);
        let expanded = form(false);
        let mut motion = Motion::default();
        motion.change_form(start, form(true), &expanded, true, (true, true));

        let mut now = start;
        let mut height = 60.0;
        let mut samples = 0;
        loop {
            motion.sample(now, Some(frame), None, None);
            let shape = motion.shape(&expanded);
            assert!((height..=expanded.height).contains(&shape.height));
            assert!((0.0..=1.0).contains(&motion.content(&expanded).1));
            height = shape.height;
            samples += 1;
            let Some(delay) = motion.delay(now) else {
                break;
            };
            assert!(delay >= frame / 2 && delay <= frame * 3 / 2);
            let next = now + delay;
            assert!(next > now && next <= start + ms(220));
            now = match samples {
                1 => {
                    assert_eq!(next, start + frame);
                    next + ms(1)
                }
                2 => {
                    assert_eq!(next, start + frame * 2);
                    start + frame * 4 - ms(1)
                }
                3 => {
                    assert_eq!(next, start + frame * 5);
                    next
                }
                _ => next,
            };
        }
        assert_eq!(now, start + ms(220));
        assert_eq!(motion.shape(&expanded), form::Shape::from(&expanded));
        assert_eq!(motion.content(&expanded).1, 1.0);
        assert_eq!(motion.delay(now + frame), None);
    }
}

#[test]
fn two_rapid_reversals_keep_the_last_sample_and_discard_old_deadlines() {
    for hz in [60, 120, 144] {
        let frame = Duration::from_secs_f64(1.0 / f64::from(hz));
        let mut motion = Motion::default();
        let mut next = form(false);
        motion.change_form(ms(0), form(true), &next, true, (true, true));
        let mut now = frame * 3;
        for expanding in [false, true] {
            motion.sample(now, Some(frame), None, None);
            let before = motion.shape(&next);
            let (layout, alpha, offset) = motion.content(&next);
            let visible = (layout.height, alpha, offset);
            let previous = next;
            next = form(!expanding);
            now += frame + ms(1);
            motion.change_form(now, previous, &next, expanding, (true, true));
            motion.sample(now, Some(frame), None, None);
            assert_eq!(motion.shape(&next), before);
            let (layout, alpha, offset) = motion.content(&next);
            assert_eq!((layout.height, alpha, offset), visible);
            assert_eq!(motion.delay(now), Some(frame));
            now += frame;
        }
        motion.sample(now + ms(220), Some(frame), None, None);
        assert_eq!(motion.shape(&next), form::Shape::from(&next));
        assert_eq!(motion.delay(now + ms(220)), None);
    }
}

fn segment(x: f32, y: f32) -> Layout {
    let mut layout = Layout::default();
    layout.elements.push(Element {
        paint: Paint::Period(Period::Today),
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
    motion.sample(ms(28), FRAME, None, None);
    let before = motion.period(selector(&b).unwrap());
    assert!((before.x - 70.0).abs() < 0.01);
    assert_eq!(motion.delay(ms(28)), Some(ms(20)));

    // The next input arrived long after the last visible sample.
    motion.select(ms(64), &b, &c);
    motion.sample(ms(64), FRAME, None, None);
    assert_eq!(motion.period(selector(&c).unwrap()), before);
    motion.sample(ms(201), FRAME, None, None);
    assert_eq!(motion.delay(ms(201)), Some(ms(3)));
    motion.sample(ms(204), FRAME, None, None);
    assert_eq!(motion.period(selector(&c).unwrap()), selector(&c).unwrap());
    assert_eq!(motion.delay(ms(204)), None);
}

#[test]
fn a_press_can_interrupt_hover_and_reduced_motion_finishes_immediately() {
    let mut motion = Motion::default();
    let button = Some(Command::Account);
    motion.sample(ms(0), FRAME, button, None);
    motion.sample(ms(40), FRAME, button, None);
    motion.sample(ms(64), FRAME, button, button);
    assert_eq!(motion.highlight(Command::Account), 0.0275);
    motion.sample(ms(144), FRAME, button, button);
    assert_eq!(motion.highlight(Command::Account), 0.12);
    assert_eq!(motion.delay(ms(144)), None);

    motion.select(ms(144), &segment(0.0, 0.0), &segment(100.0, 0.0));
    motion.sample(ms(149), FRAME, None, None);
    assert!(motion.delay(ms(149)).is_some());
    motion.sample(ms(150), None, None, None);
    assert_eq!(motion.highlight(Command::Account), 0.0);
    assert!(motion.period.is_none());
    assert_eq!(motion.delay(ms(150)), None);
}

#[test]
fn cancelling_before_the_first_changed_frame_leaves_no_wake() {
    let a = segment(20.0, 0.0);
    let b = segment(120.0, 0.0);
    let mut motion = Motion::default();
    motion.select(ms(0), &a, &b);
    motion.sample(ms(0), FRAME, Some(Command::Account), None);
    assert!(motion.delay(ms(0)).is_some());

    motion.select(ms(5), &b, &a);
    motion.sample(ms(5), FRAME, None, None);
    assert_eq!(motion.period(selector(&a).unwrap()), selector(&a).unwrap());
    assert_eq!(motion.highlight(Command::Account), 0.0);
    assert_eq!(motion.delay(ms(5)), None);
}

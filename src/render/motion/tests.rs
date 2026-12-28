use super::*;
use crate::render::layout::Element;

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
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

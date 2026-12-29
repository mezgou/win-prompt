//! Finite transitions on the UI thread's monotonic clock. The message pump
//! sleeps indefinitely once the last visible interpolation has settled.

mod form;
mod meter;

use std::time::Duration;

use super::layout::{Box2, Layout, Paint};
use crate::app::Command;

const WASH: Duration = Duration::from_millis(80);
const HOVER: f32 = 0.055;
const PRESS: f32 = 0.12;
const PERIOD: Duration = Duration::from_millis(140);

#[derive(Clone, Copy)]
struct Timing {
    start: Duration,
    length: Duration,
}

impl Timing {
    fn fraction(self, now: Duration) -> f32 {
        let elapsed = now.saturating_sub(self.start);
        if elapsed >= self.length {
            return 1.0;
        }
        elapsed.as_secs_f32() / self.length.as_secs_f32()
    }

    fn end(self) -> Duration {
        self.start.saturating_add(self.length)
    }

    fn wake(self, now: Duration, interval: Duration) -> Option<Duration> {
        let end = self.end();
        if now >= end {
            return None;
        }

        // Stay on the transition's original cadence. Count a late sample
        // against the nearest slot instead of replaying missed frames.
        let half = interval / 2;
        let elapsed = now.saturating_sub(self.start);
        let slot = (elapsed + half).as_nanos() / interval.as_nanos();
        // Even at 1 ns per slot, the longest curve has only 220 million slots.
        let next = self.start.saturating_add(interval * (slot as u32 + 1));
        // A final fraction of a frame needs only the exact endpoint.
        Some(if next.saturating_add(half) >= end {
            end
        } else {
            next
        })
    }
}

// Solve the time coordinate of the cubic Bézier first. Using elapsed time
// directly as the curve parameter would give the wrong acceleration.
fn ease(t: f32, x1: f32, x2: f32) -> f32 {
    if t <= 0.0 || t >= 1.0 {
        return t.clamp(0.0, 1.0);
    }

    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..16 {
        let u = (lo + hi) * 0.5;
        let v = 1.0 - u;
        let x = u * (3.0 * v * (v * x1 + u * x2) + u * u);
        if x < t {
            lo = u;
        } else {
            hi = u;
        }
    }

    let u = (lo + hi) * 0.5;
    u * u * (3.0 - 2.0 * u)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    if t >= 1.0 { b } else { a + (b - a) * t }
}

#[derive(Clone, Copy)]
struct Fill {
    command: Command,
    timing: Timing,
    from: f32,
    to: f32,
}

impl Fill {
    fn alpha(self, now: Duration) -> f32 {
        mix(self.from, self.to, self.timing.fraction(now))
    }
}

struct Selector {
    timing: Timing,
    from: Box2,
    to: Box2,
}

impl Selector {
    fn position(&self, now: Duration) -> Box2 {
        let t = ease(self.timing.fraction(now), 0.2, 0.0);
        Box2::new(
            mix(self.from.x, self.to.x, t),
            mix(self.from.y, self.to.y, t),
            mix(self.from.w, self.to.w, t),
            mix(self.from.h, self.to.h, t),
        )
    }
}

fn selector(layout: &Layout) -> Option<Box2> {
    layout
        .elements
        .iter()
        .find_map(|e| matches!(e.paint, Paint::Period(_)).then_some(e.bounds))
}

#[derive(Default)]
pub(crate) struct Motion {
    form: Option<form::Change>,
    fills: Vec<Fill>,
    meters: Vec<meter::Change>,
    period: Option<Selector>,
    now: Duration,
    wake: Option<Duration>,
}

impl Motion {
    pub(crate) fn delay(&self, now: Duration) -> Option<Duration> {
        self.wake.map(|at| at.saturating_sub(now))
    }

    pub(crate) fn select(&mut self, now: Duration, previous: &Layout, next: &Layout) {
        let (Some(old), Some(to)) = (selector(previous), selector(next)) else {
            self.period = None;
            return;
        };
        if old == to {
            return;
        }

        let from = self.period.as_ref().map_or(old, |p| p.position(self.now));
        self.period = (from != to).then_some(Selector {
            timing: Timing {
                start: now,
                length: PERIOD,
            },
            from,
            to,
        });
    }

    /// A missing display interval requests immediate, reduced-motion feedback.
    pub(crate) fn sample(
        &mut self,
        now: Duration,
        interval: Option<Duration>,
        hover: Option<Command>,
        pressed: Option<Command>,
    ) {
        let interval = interval.filter(|step| !step.is_zero());
        let length = if interval.is_some() {
            WASH
        } else {
            self.form = None;
            self.period = None;
            self.fills.clear();
            self.meters.clear();
            Duration::ZERO
        };
        let target = |command| {
            if hover != Some(command) {
                0.0
            } else if pressed == Some(command) {
                PRESS
            } else {
                HOVER
            }
        };

        if let Some(command) = hover
            && !self.fills.iter().any(|f| f.command == command)
        {
            self.fills.push(Fill {
                command,
                timing: Timing { start: now, length },
                from: 0.0,
                to: target(command),
            });
        }
        for fill in &mut self.fills {
            let to = target(fill.command);
            if to != fill.to {
                fill.from = fill.alpha(self.now);
                fill.to = to;
                let length = if fill.from == to {
                    Duration::ZERO
                } else {
                    length
                };
                fill.timing = Timing { start: now, length };
            }
        }
        self.now = now;
        self.fills.retain(|f| f.to > 0.0 || now < f.timing.end());
        self.meters.retain(|m| now < m.timing.end());
        if self.period.as_ref().is_some_and(|p| now >= p.timing.end()) {
            self.period = None;
        }
        if self
            .form
            .as_ref()
            .is_some_and(|form| now >= form.timing.end())
        {
            self.form = None;
        }
        self.wake = interval.and_then(|step| {
            self.fills
                .iter()
                .map(|fill| fill.timing)
                .chain(self.meters.iter().map(|m| m.timing))
                .chain(self.period.as_ref().map(|p| p.timing))
                .chain(self.form.as_ref().map(|f| f.timing))
                .filter_map(|timing| timing.wake(now, step))
                .min()
        });
    }

    pub(super) fn highlight(&self, command: Command) -> f32 {
        self.fills
            .iter()
            .find(|f| f.command == command)
            .map_or(0.0, |f| f.alpha(self.now))
    }

    pub(super) fn pressure(&self, command: Command) -> f32 {
        ((self.highlight(command) - HOVER) / (PRESS - HOVER)).clamp(0.0, 1.0)
    }

    pub(super) fn period(&self, bounds: Box2) -> Box2 {
        self.period
            .as_ref()
            .map_or(bounds, |p| p.position(self.now))
    }
}

#[cfg(test)]
mod tests;

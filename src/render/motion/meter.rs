//! Interpolate only the painted fraction. A meter never moves a hit target
//! or delays publication of the new observation.

use std::rc::Rc;

use super::{Duration, Layout, Motion, Paint, Timing, ease, mix};
use crate::app::view::QuotaWindow;
use crate::render::layout::Meter;

const ALLOWANCE: Duration = Duration::from_millis(160);

pub(super) struct Change {
    pub(super) timing: Timing,
    window: Rc<QuotaWindow>,
    from: f32,
    to: f32,
}

impl Change {
    fn fraction(&self, now: Duration) -> f32 {
        mix(
            self.from,
            self.to,
            ease(self.timing.fraction(now), 0.2, 0.0),
        )
    }
}

fn visible(layout: &Layout) -> impl Iterator<Item = (&Rc<QuotaWindow>, f32)> {
    layout.elements.iter().filter_map(|element| {
        // Expanded mutes the whole group while any reset is unconfirmed.
        // Compact replaces it with a status and has no rings in that case.
        let (Paint::Ring(meter) | Paint::Track(meter, false)) = &element.paint else {
            return None;
        };
        layout.visible(element.bounds)?;
        Some((meter.window.as_ref()?, meter.fraction()))
    })
}

impl Motion {
    pub(crate) fn retain_meters(&mut self, layout: &Layout) {
        self.meters
            .retain(|m| visible(layout).any(|(window, _)| *window == m.window));
    }

    pub(crate) fn update_meters(&mut self, now: Duration, previous: &Layout, next: &Layout) {
        self.retain_meters(next);
        for (window, to) in visible(next) {
            let Some((_, last)) = visible(previous).find(|(old, _)| *old == window) else {
                continue;
            };
            if last == to {
                continue;
            }

            // A delayed reply may precede the next frame. Resume at the last
            // submitted sample, never at the position predicted for reply time.
            let from = match self.meters.iter().position(|m| m.window == *window) {
                Some(i) => self.meters.swap_remove(i).fraction(self.now),
                None => last,
            };
            if from != to {
                self.meters.push(Change {
                    timing: Timing {
                        start: now,
                        length: ALLOWANCE,
                    },
                    window: Rc::clone(window),
                    from,
                    to,
                });
            }
        }
    }

    pub(in crate::render) fn fraction(&self, meter: &Meter) -> f32 {
        self.meters
            .iter()
            .find(|m| meter.window.as_ref() == Some(&m.window))
            .map_or_else(|| meter.fraction(), |m| m.fraction(self.now))
    }
}

#[cfg(test)]
mod tests;

//! Interpolate only the rounded surface. Each side keeps its measured text
//! layout, aligned to the same corner as the host window.

use super::{Duration, Layout, Motion, Timing, ease, mix};
use crate::app::presentation::{Outline, pixel_size};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shape {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) radius: f32,
}

impl From<&Layout> for Shape {
    fn from(layout: &Layout) -> Self {
        Self {
            width: layout.width,
            height: layout.height,
            radius: layout.radius,
        }
    }
}

impl Shape {
    pub(crate) fn outline(self, size: (i32, i32), scale: f32) -> Outline {
        Outline::new(size, self.radius * scale)
    }

    fn between(self, to: Self, t: f32) -> Self {
        Self {
            width: mix(self.width, to.width, t),
            height: mix(self.height, to.height, t),
            radius: mix(self.radius, to.radius, t),
        }
    }
}

pub(super) struct Change {
    pub(super) timing: Timing,
    from: Shape,
    from_progress: f32,
    progress: f32,
    to: Shape,
    expanding: bool,
    remaining: f32,
    outgoing: Option<Layout>,
    outgoing_alpha: f32,
    incoming_alpha: f32,
    corner: (bool, bool),
}

impl Change {
    fn shape(&self) -> Shape {
        if self.progress >= 1.0 {
            return self.to;
        }
        let fraction = (self.progress - self.from_progress) / (1.0 - self.from_progress);
        self.from.between(self.to, fraction)
    }

    /// Return the visible layout, its opacity and whether it is leaving.
    fn content<'a>(&'a self, next: &'a Layout, now: Duration) -> (&'a Layout, f32, bool) {
        let total = if self.expanding { 220.0 } else { 180.0 };
        let elapsed = self.timing.fraction(now) * total;
        if elapsed < 60.0
            && let Some(old) = &self.outgoing
        {
            return (old, self.outgoing_alpha * (1.0 - elapsed / 60.0), true);
        }

        let (start, length) = if self.expanding {
            (60.0, 120.0)
        } else {
            (90.0, 90.0)
        };
        let fraction = if self.incoming_alpha > 0.0 {
            (elapsed / length).min(1.0)
        } else {
            ((elapsed - start) / length).clamp(0.0, 1.0)
        };
        (next, mix(self.incoming_alpha, 1.0, fraction), false)
    }
}

impl Motion {
    pub(crate) fn change_form(
        &mut self,
        now: Duration,
        previous: Layout,
        next: &Layout,
        expanding: bool,
        corner: (bool, bool),
    ) {
        let mut from = Shape::from(&previous);
        let mut remaining = 1.0;
        let (mut outgoing_alpha, mut incoming_alpha) = (1.0, 0.0);
        let mut returning = false;
        if let Some(active) = self.form.take() {
            // Reverse at the last submitted geometry. A delayed input message
            // must not jump ahead to a frame that was never painted.
            from = active.shape();
            remaining = 1.0 - active.remaining * (1.0 - active.progress);
            let (_, alpha, leaving) = active.content(&previous, self.now);
            if leaving {
                incoming_alpha = alpha;
                returning = true;
            } else {
                outgoing_alpha = alpha;
            }
        }

        *self = Self::default();
        let length = Duration::from_millis(if expanding { 220 } else { 180 }).mul_f32(remaining);
        if length < Duration::from_millis(1) {
            return;
        }
        self.form = Some(Change {
            timing: Timing { start: now, length },
            from,
            from_progress: 0.0,
            progress: 0.0,
            to: Shape::from(next),
            expanding,
            remaining,
            outgoing: (!returning).then_some(previous),
            outgoing_alpha,
            incoming_alpha,
            corner,
        });
    }

    pub(crate) fn moving(&self) -> bool {
        self.form.is_some()
    }

    // Sample the curve once for placement, clipping, painting and any reversal
    // before the next frame. The two content fades keep their linear clock.
    pub(super) fn sample_form(&mut self) {
        let Some(form) = &mut self.form else {
            return;
        };
        if self.now >= form.timing.end() {
            self.form = None;
            return;
        }

        let t = form.timing.fraction(self.now);
        form.progress = if form.expanding {
            ease(t, 0.2, 0.0)
        } else {
            ease(t, 0.4, 0.2)
        };
    }

    /// Preserve the last submitted shape and the original deadline on reflow.
    /// Only a still-visible outgoing layout needs the new observation too.
    pub(crate) fn refresh_form(&mut self, now: Duration, next: &Layout) -> Option<&mut Layout> {
        let form = self.form.as_mut()?;
        let to = Shape::from(next);
        if form.to != to {
            form.from = form.shape();
            form.from_progress = form.progress;
            form.to = to;
        }
        let (_, _, leaving) = form.content(next, now);
        if !leaving {
            form.outgoing = None;
        }
        form.outgoing.as_mut()
    }

    pub(crate) fn shape(&self, next: &Layout) -> Shape {
        self.form
            .as_ref()
            .map_or_else(|| Shape::from(next), Change::shape)
    }

    pub(in crate::render) fn content<'a>(
        &'a self,
        next: &'a Layout,
    ) -> (&'a Layout, f32, (f32, f32)) {
        let Some(form) = &self.form else {
            return (next, 1.0, (0.0, 0.0));
        };
        let shape = form.shape();
        let (layout, alpha, _) = form.content(next, self.now);
        let x = if form.corner.0 {
            shape.width - layout.width
        } else {
            0.0
        };
        let y = if form.corner.1 {
            shape.height - layout.height
        } else {
            0.0
        };
        (layout, alpha, (x, y))
    }

    pub(in crate::render) fn surface(&self, size: (i32, i32), scale: f32) -> (i32, i32) {
        let Some(form) = &self.form else {
            return size;
        };
        // One allocation covers all intermediate shapes. The root and HWND
        // clip the sprite to the currently visible size without stretching it.
        let (w, h) = pixel_size(
            form.from.width.max(form.to.width),
            form.from.height.max(form.to.height),
            scale,
        );
        (size.0.max(w), size.1.max(h))
    }
}

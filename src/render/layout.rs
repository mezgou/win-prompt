//! Shared logical geometry for paint, input and accessibility.

mod compact;
mod expanded;
mod viewport;

use std::rc::Rc;

use windows::Win32::Foundation::{E_INVALIDARG, RECT};
use windows::core::Result;

use super::text::{Label, Style, Text};
use crate::app::Command;
use crate::app::presentation::{Form, Outline, pixel_size};
use crate::app::view::{Limit, QuotaWindow, View};
use crate::domain::period::Period;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Box2 {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

impl Box2 {
    pub(super) fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub(super) fn inset(self, amount: f32) -> Self {
        Self::new(
            self.x + amount,
            self.y + amount,
            self.w - 2.0 * amount,
            self.h - 2.0 * amount,
        )
    }

    #[cfg(test)]
    pub(crate) fn contains(self, point: (f32, f32)) -> bool {
        point.0 >= self.x
            && point.0 < self.x + self.w
            && point.1 >= self.y
            && point.1 < self.y + self.h
    }

    // Round shared edges, including after scrolling. A pointer and a UIA
    // client must agree on which control owns a fractional boundary pixel.
    pub(crate) fn pixels(self, scale: f32, (x, y): (i32, i32)) -> RECT {
        let px = |value: f32| (value * scale).round() as i32;
        let mut top = px(self.y);
        let mut bottom = px(self.y + self.h);
        if top == bottom && self.h > 0.0 {
            // A scroll clip may leave less than half a pixel of a row.
            // Keep the pixel covering its visible center available to both clients.
            top = ((self.y + self.h / 2.0) * scale).floor() as i32;
            bottom = top + 1;
        }
        RECT {
            left: x + px(self.x),
            top: y + top,
            right: x + px(self.x + self.w),
            bottom: y + bottom,
        }
    }

    pub(crate) fn contains_pixel(self, (x, y): (i32, i32), scale: f32) -> bool {
        let b = self.pixels(scale, (0, 0));
        (b.left..b.right).contains(&x) && (b.top..b.bottom).contains(&y)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ink {
    Primary,
    Secondary,
    Unselected(Period),
    Selection,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Symbol {
    Lockup,
    Blossom,
    Icon,
    Open,
    Collapse,
    Clock,
    Back,
}

#[derive(PartialEq)]
pub(super) struct Meter {
    pub(super) percent: u8,
    pub(super) window: Option<Rc<QuotaWindow>>,
}

impl Meter {
    fn new(limit: &Limit) -> Option<Self> {
        Some(Self {
            percent: limit.remaining?,
            window: limit.window.clone(),
        })
    }

    pub(super) fn fraction(&self) -> f32 {
        f32::from(self.percent) / 100.0
    }
}

#[derive(PartialEq)]
pub(super) enum Paint {
    Text(Label, Ink),
    Symbol(Symbol),
    Track(Meter, bool),
    Ring(Meter),
    Divider,
    Selector,
    Period(Period),
    Collapse,
    Action { selected: bool },
}

#[derive(PartialEq)]
pub(super) struct Element {
    pub(super) bounds: Box2,
    pub(super) paint: Paint,
}

pub(crate) struct Target {
    pub(crate) bounds: Box2,
    pub(crate) command: Option<Command>,
    pub(crate) name: String,
    pub(crate) remaining: Option<u8>,
}

#[derive(Default)]
pub(crate) struct Layout {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) radius: f32,
    pub(crate) drag: Box2,
    pub(crate) targets: Vec<Target>,
    pub(crate) tabs: Vec<Command>,
    pub(super) elements: Vec<Element>,
    viewport: viewport::Viewport,
    side: f32,
}

impl Layout {
    #[cfg(test)]
    pub(crate) fn first_meter_ink(&self) -> Box2 {
        self.elements
            .iter()
            .find(|e| matches!(e.paint, Paint::Track(..) | Paint::Ring(_)))
            .unwrap()
            .bounds
            .inset(-5.0)
    }

    /// Accessible names can change without changing the pixels, for example
    /// an exact token count below the displayed precision or a Compact reset.
    pub(crate) fn same_paint(&self, other: &Self) -> bool {
        let target = |t: &Target| (t.command, t.bounds);
        self.width == other.width
            && self.height == other.height
            && self.radius == other.radius
            && self.viewport == other.viewport
            && self.elements == other.elements
            && self
                .targets
                .iter()
                .map(target)
                .eq(other.targets.iter().map(target))
    }

    #[cfg(test)]
    pub(crate) fn measure(view: &View, text: &mut Text) -> Result<Self> {
        Self::measure_in(view, text, (1920.0, 1080.0), 1.0, true)
    }

    /// The work area is in widget layout units. Windows text size only
    /// affects type and the space it needs, independently of widget scale.
    pub(crate) fn measure_in(
        view: &View,
        text: &mut Text,
        work: (f32, f32),
        text_scale: f32,
        provider_logo: bool,
    ) -> Result<Self> {
        Self::measure_form(view, view.form, text, work, text_scale, provider_logo)
    }

    pub(crate) fn measure_form(
        view: &View,
        form: Form,
        text: &mut Text,
        work: (f32, f32),
        text_scale: f32,
        provider_logo: bool,
    ) -> Result<Self> {
        if [work.0, work.1, text_scale]
            .into_iter()
            .any(|v| !v.is_finite() || v < 1.0)
        {
            return Err(E_INVALIDARG.into());
        }
        text.set_scale(text_scale);
        let mut layout = Layout::default();
        if form == Form::Compact {
            layout.compact(view, text, work, provider_logo)?;
        } else {
            layout.expanded(view, text, work, provider_logo)?;
        }

        let buckets = || {
            layout.targets.iter().filter_map(|t| match t.command {
                Some(Command::Bucket(i)) => Some(i),
                _ => None,
            })
        };
        let stop = buckets()
            .find(|&i| view.bucket.as_ref().is_some_and(|(active, _)| i == *active))
            .or_else(|| buckets().next());
        layout.tabs = layout
            .targets
            .iter()
            .filter_map(|target| target.command)
            .filter(|command| !matches!(command, Command::Select(p) if *p != view.period))
            .filter(|command| !matches!(command, Command::Bucket(i) if Some(*i) != stop))
            .collect();
        Ok(layout)
    }

    // A captured button-up can arrive beyond the window region. Empty space
    // inside the outline is clickable on the summary, unlike the cut corners.
    pub(crate) fn contains_pixel(&self, point: (i32, i32), scale: f32) -> bool {
        let size = pixel_size(self.width, self.height, scale);
        Outline::new(size, self.radius * scale).contains(point.0, point.1)
    }

    pub(crate) fn hit(&self, point: (i32, i32), scale: f32) -> Option<&Target> {
        if !self.contains_pixel(point, scale) {
            return None;
        }
        self.targets.iter().find(|t| {
            self.visible(t.bounds)
                .is_some_and(|b| b.contains_pixel(point, scale))
        })
    }

    fn item(&mut self, bounds: Box2, paint: Paint) {
        self.elements.push(Element { bounds, paint });
    }

    fn button(&mut self, bounds: Box2, command: Command, name: impl Into<String>) {
        self.targets.push(Target {
            bounds,
            command: Some(command),
            name: name.into(),
            remaining: None,
        });
    }

    fn label(&mut self, label: Label, bounds: Box2, ink: Ink, center: bool) {
        let x = if center {
            bounds.x + (bounds.w - label.width) / 2.0
        } else {
            bounds.x
        };
        let y = bounds.y + (bounds.h - label.height) / 2.0;
        self.item(
            Box2::new(x, y, label.width, label.height),
            Paint::Text(label, ink),
        );
    }

    fn body(&self) -> f32 {
        self.width - 2.0 * self.side
    }

    fn row(&self, y: f32, height: f32) -> Box2 {
        Box2::new(self.side, y, self.body(), height)
    }
}

#[cfg(test)]
mod adaptation;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::view::Sample;
    use crate::app::{AppState, Event};
    use crate::domain::period::Period;

    fn sample(kind: Sample) -> AppState {
        let mut state = AppState::default();
        state.sample = Some(kind);
        state
    }

    #[test]
    fn standard_shapes_share_paint_and_hit_geometry() {
        let mut text = Text::new().unwrap();
        for (kind, compact_api, width, height) in [
            (Sample::Standard, false, 272.0, 400.0),
            (Sample::Weekly, false, 200.0, 336.0),
            (Sample::Standard, true, 368.0, 400.0),
            (Sample::Weekly, true, 336.0, 336.0),
        ] {
            let mut state = sample(kind);
            if compact_api {
                state.update(Event::Command(Command::CompactApi), &[]);
            }

            let capsule = Layout::measure(&View::new(&state), &mut text).unwrap();
            assert_eq!((capsule.width, capsule.height), (width, 60.0));
            assert_eq!(capsule.tabs, [Command::Open]);
            assert!(capsule.hit((0, 0), 1.0).is_none());
            assert!(capsule.hit((1, 30), 1.0).is_some());
            for (scale, first) in [(1.0, 22), (1.25, 28)] {
                for y in [0, (60.0 * scale) as i32 - 1] {
                    let hit = |x| capsule.hit((x, y), scale).and_then(|t| t.command);
                    assert_eq!(hit(first), Some(Command::Open));
                    assert_eq!(hit(first - 1), None);
                }
            }

            state.update(Event::Command(Command::Open), &[]);
            let card = Layout::measure(&View::new(&state), &mut text).unwrap();
            assert_eq!((card.width, card.height), (376.0, height));
            assert_eq!(
                card.tabs,
                [
                    Command::Account,
                    Command::Collapse,
                    Command::Select(Period::Today),
                    Command::Tokens,
                    Command::Cost,
                ]
            );
            assert!(card.drag.contains_pixel((260, 32), 1.0));
            assert_eq!(
                card.hit((340, 36), 1.0).unwrap().command,
                Some(Command::Collapse)
            );
            assert_eq!(
                card.hit((176, height as i32 - 122), 1.0).unwrap().command,
                Some(Command::Select(Period::SevenDays))
            );
        }
    }

    #[test]
    fn full_amounts_leave_a_gap_and_labels_align() {
        let mut text = Text::new().unwrap();
        let mut state = sample(Sample::Full);
        state.update(Event::Command(Command::Open), &[]);

        let card = Layout::measure(&View::new(&state), &mut text).unwrap();
        let labels: Vec<_> = card
            .elements
            .iter()
            .filter(|e| {
                matches!(e.paint, Paint::Text(..)) && e.bounds.y > 60.0 && e.bounds.y < 240.0
            })
            .map(|e| e.bounds)
            .collect();

        assert!(labels[0].x + labels[0].w + 10.0 <= labels[1].x);
        assert_eq!(labels[1].x, labels[4].x);
    }
}

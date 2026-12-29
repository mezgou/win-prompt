//! The header never scrolls. Visible bounds are shared by hit testing and UIA.

use super::{Box2, Layout};
use crate::app::Command;

const BOTTOM: f32 = 16.0;

#[derive(Default, PartialEq)]
pub(super) struct Viewport {
    pub(super) top: f32,
    pub(super) offset: f32,
    pub(super) range: f32,
}

impl Layout {
    pub(crate) fn fit(&mut self, max_height: f32, offset: f32, focus: Option<Command>) {
        let total = self.height;
        self.height = total.min(max_height.max(self.viewport.top + BOTTOM + 1.0));
        self.viewport.range = (total - self.height).max(0.0);
        self.viewport.offset = offset.clamp(0.0, self.viewport.range);

        // A shorter work area or a new notice can move unchanged focus out of view.
        if let Some(command) = focus {
            self.show(command);
        }
    }

    pub(crate) fn scroll(&mut self, amount: f32) -> bool {
        let next = (self.viewport.offset + amount).clamp(0.0, self.viewport.range);
        if next == self.viewport.offset {
            return false;
        }
        self.viewport.offset = next;
        true
    }

    pub(crate) fn scrollable(&self) -> bool {
        self.viewport.range > 0.0
    }

    pub(crate) fn offset(&self) -> f32 {
        self.viewport.offset
    }

    fn show(&mut self, command: Command) {
        let Some(target) = self
            .targets
            .iter()
            .find(|item| item.command == Some(command))
        else {
            return;
        };
        self.viewport.offset = self.reveal_offset(target.bounds);
    }

    /// Maximum offset and body height. The fixed header and bottom inset
    /// are excluded from the visible fraction reported by UI Automation.
    pub(crate) fn viewport(&self) -> Option<(f32, f32)> {
        self.clip().map(|body| (self.viewport.range, body.h))
    }

    pub(crate) fn reveal_offset(&self, row: Box2) -> f32 {
        if row.y < self.viewport.top || !self.scrollable() {
            return self.offset();
        }

        // On very short monitors use the available margin before clipping
        // part of a focus target that could otherwise fit in full.
        let spare = self.height - self.viewport.top - BOTTOM - row.h;
        let margin = (spare / 2.0).clamp(0.0, 4.0);
        let start = row.y - self.offset() - self.viewport.top - margin;
        let end = row.y + row.h - self.offset() - self.height + BOTTOM + margin;
        let amount = if start < 0.0 {
            start
        } else {
            start.min(end.max(0.0))
        };
        (self.offset() + amount).clamp(0.0, self.viewport.range)
    }

    pub(crate) fn visible(&self, mut bounds: Box2) -> Option<Box2> {
        if self.viewport.range == 0.0 || bounds.y < self.viewport.top {
            return Some(bounds);
        }
        bounds.y -= self.offset();
        let bottom = (bounds.y + bounds.h).min(self.height - BOTTOM);
        bounds.y = bounds.y.max(self.viewport.top);
        bounds.h = bottom - bounds.y;
        (bounds.h > 0.0).then_some(bounds)
    }

    pub(in crate::render) fn clip(&self) -> Option<Box2> {
        let top = self.viewport.top;
        (self.viewport.range > 0.0)
            .then(|| Box2::new(0.0, top, self.width, self.height - top - BOTTOM))
    }

    pub(in crate::render) fn thumb(&self) -> Option<Box2> {
        let clip = self.clip()?;
        let height = (clip.h * clip.h / (clip.h + self.viewport.range))
            .max(16.0)
            .min(clip.h);
        let y = clip.y + (clip.h - height) * self.offset() / self.viewport.range;
        Some(Box2::new(self.width - 12.0, y, 3.0, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::view::{Block, Sample, View};
    use crate::app::{AppState, Event};
    use crate::render::Text;

    fn check_targets(layout: &Layout) {
        for target in &layout.targets {
            let Some(b) = layout.visible(target.bounds) else {
                continue;
            };
            assert!(b.y >= 0.0 && b.y + b.h <= layout.height && b.h > 0.0);
            assert!(b.x >= 0.0 && b.x + b.w <= layout.width);
            let mid = ((b.x + b.w / 2.0) as i32, (b.y + b.h / 2.0) as i32);
            assert_eq!(layout.hit(mid, 1.0).unwrap().name, target.name);
        }
    }

    #[test]
    fn short_work_area_keeps_header_and_focused_footer_reachable() {
        let mut state = AppState::new(Some(Sample::Standard), false);
        state.update(Event::Command(Command::Open), &[]);
        let mut text = Text::new().unwrap();
        let mut layout = Layout::measure(&View::new(&state), &mut text).unwrap();
        layout.fit(234.0, 0.0, None);
        assert!(layout.scrollable());
        let footer = layout
            .targets
            .iter()
            .find(|t| t.command == Some(Command::Cost))
            .unwrap()
            .bounds;
        assert!(layout.visible(footer).is_none());
        check_targets(&layout);

        layout.show(Command::Cost);
        assert_eq!(layout.visible(footer).unwrap().h, footer.h);
        assert_eq!(
            layout.hit((330, 33), 1.0).unwrap().command,
            Some(Command::Collapse)
        );
        check_targets(&layout);

        layout.scroll(f32::MAX);
        assert!(!layout.scroll(1.0));
        assert_eq!(layout.offset(), 166.0);
        check_targets(&layout);
        assert!(layout.scroll(-f32::MAX));
        assert!(!layout.scroll(-1.0));
    }

    #[test]
    fn long_details_can_scroll_to_the_end_without_scrolling_back_away() {
        let mut state = AppState::new(Some(Sample::Weekly), false);
        state.update(Event::Command(Command::Cost), &[]);
        let mut view = View::new(&state);
        for i in 0..28 {
            view.details
                .push(Block::Text(format!("Synthetic observation {i}")));
        }
        let mut text = Text::new().unwrap();
        let mut layout = Layout::measure(&view, &mut text).unwrap();
        layout.fit(400.0, 0.0, None);

        assert_eq!(layout.thumb().unwrap().y, 60.0);
        while layout.scroll(31.5) {
            check_targets(&layout);
            assert_eq!(
                layout.hit((51, 34), 1.0).unwrap().command,
                Some(Command::Back)
            );
        }
        let last = layout.targets.last().unwrap().bounds;
        assert_eq!(layout.visible(last).unwrap().h, last.h);
        assert!((layout.thumb().unwrap().y + layout.thumb().unwrap().h - 384.0).abs() < 0.01);
    }
}

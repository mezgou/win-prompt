use super::{
    Box2, Command, E_BOUNDS, Ink, Layout, Page, Paint, Result, Style, Symbol, Target, Text, View,
    amount,
};
use crate::app::view::Block;

impl Layout {
    pub(super) fn details(&mut self, view: &View, text: &mut Text) -> Result<()> {
        let back = if view.page == Page::HistoryRemoval {
            "Cancel"
        } else {
            "Back"
        };
        let label = text.measure(back, Style::Button, None)?;
        let height = (label.height + 8.0).max(36.0);
        let width = (label.width + 32.0).max(74.0);
        self.item(
            Box2::new(26.0, 20.0 + (height - 16.0) / 2.0, 16.0, 16.0),
            Paint::Symbol(Symbol::Back),
        );
        self.label(
            label,
            Box2::new(46.0, 20.0, width - 32.0, height),
            Ink::Secondary,
            false,
        );
        self.button(Box2::new(20.0, 20.0, width, height), Command::Back, back);
        self.drag = Box2::new(20.0 + width, 20.0, self.width - width - 46.0, height);
        if self.drag.w <= 0.0 {
            return Err(E_BOUNDS.into());
        }
        self.viewport.top = 24.0 + height;

        let title = match view.page {
            Page::Usage => format!("Usage details · {}", view.period.label()),
            Page::HistoryConsent => "Local history".into(),
            Page::HistoryRemoval => "Clear local history?".into(),
            Page::Consent => "Connect to Codex".into(),
            Page::Activity => "Account activity".into(),
            _ => "Account details".into(),
        };
        let mut y = self.viewport.top + 6.0;
        y += self.note(text, &title, y, Style::Heading, Ink::Primary)? + 16.0;
        for block in &view.details {
            match block {
                Block::Button(command, label) => {
                    let selected = match command {
                        Command::Bucket(i) => {
                            view.bucket.as_ref().is_some_and(|(active, _)| i == active)
                        }
                        _ => true,
                    };
                    y += self.action(text, *command, label, y, selected)? + 8.0;
                }
                Block::Text(body) => {
                    y += self.note(text, body, y, Style::Body, Ink::Secondary)? + 12.0;
                }
                Block::Pair(key, value) => {
                    let section = match (view.page, key.as_str()) {
                        (Page::Usage, "Tokens · This PC") => Some(Command::TokenSection),
                        (Page::Usage, "API equivalent" | "Partial estimate") => {
                            Some(Command::PriceSection)
                        }
                        _ => None,
                    };
                    let height = self.pair(text, key, value, y)?;
                    self.targets.push(Target {
                        bounds: self.row(y, height),
                        name: format!("{key}, {value}"),
                        remaining: None,
                        command: section,
                    });
                    y += height + 12.0;
                }
            }
        }
        self.height = self.height.max(y + 12.0);
        Ok(())
    }

    fn pair(&mut self, text: &mut Text, key: &str, value: &str, y: f32) -> Result<f32> {
        let left = text.measure(key, Style::Body, Some(self.body()))?;
        let right = if value.contains('$') || value.contains(',') {
            amount(text, value, Style::Button, self.body())?
        } else {
            text.measure(value, Style::Button, Some(self.body()))?
        };
        let stacked =
            left.lines > 1 || right.lines > 1 || left.width + right.width + 12.0 > self.body();
        let above = left.height.max(24.0);
        let height = right.height.max(24.0);
        let mut bounds = self.row(y, height);
        if stacked {
            bounds.y += above + 3.0;
        } else {
            bounds.x += bounds.w - right.width;
            bounds.w = right.width;
        }

        self.label(left, self.row(y, above), Ink::Secondary, false);
        self.label(right, bounds, Ink::Primary, false);
        let total = above.max(bounds.y - y + height) + 6.0;
        self.item(self.row(y + total - 1.0, 1.0), Paint::Divider);
        Ok(total)
    }
}

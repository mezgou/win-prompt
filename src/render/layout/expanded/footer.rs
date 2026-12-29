use super::{Box2, Command, Ink, Layout, Paint, Result, Style, Text, View, amount};
use crate::domain::period::Period;

impl Layout {
    pub(super) fn footer(&mut self, view: &View, text: &mut Text, mut y: f32) -> Result<()> {
        self.height = self.height.max(y + 134.0);
        let Some(usage) = &view.usage else {
            let bottom = self.notice(text, &view.local, y + 10.0)?;
            self.height = self.height.max(bottom + 24.0);
            return Ok(());
        };

        if !view.local.title.is_empty() {
            y += self.note(text, &view.local.title, y, Style::Body, Ink::Secondary)? + 8.0;
        }
        y += self.periods(view, text, y)? + 20.0;
        let price = if usage.partial {
            "API · Partial"
        } else {
            "API equivalent"
        };
        let tokens = if usage.incomplete {
            "Tokens · Partial"
        } else {
            "Tokens · This PC"
        };
        let items = [
            (tokens, &usage.tokens, Command::Tokens),
            (price, &usage.cost, Command::Cost),
        ];

        // Keep both targets and their separator independent of the width
        // of a particular value. Stack only after measuring the captions too.
        let half = self.body() / 2.0;
        let mut stacked = false;
        for (caption, value, _) in items {
            stacked |= text.measure(caption, Style::Caption, None)?.width > half - 24.0
                || text.measure(value, Style::Value, None)?.width > half - 24.0;
        }
        let width = if stacked { self.body() } else { half - 24.0 };
        let scale = text.scale();
        let mut bottom = y;
        for (index, (caption, value, command)) in items.into_iter().enumerate() {
            let title = text.measure(caption, Style::Caption, Some(width))?;
            let label = amount(text, value, Style::Value, width)?;
            let caption_h = title.height.max(18.0 * scale);
            let value_h = if label.lines > 1 {
                label.height
            } else {
                30.0 * scale
            };
            let height = caption_h + 4.0 + value_h;

            let mut bounds = self.row(y, height);
            if stacked && index == 1 {
                self.item(self.row(bottom + 8.0, 1.0), Paint::Divider);
                bounds.y = bottom + 16.0;
            } else if !stacked {
                bounds.x += index as f32 * half;
                bounds.w = half;
            }

            let x = if index == 1 && !stacked {
                bounds.x + 24.0
            } else {
                bounds.x
            };
            self.label(
                title,
                Box2::new(x, bounds.y, width, caption_h),
                Ink::Secondary,
                false,
            );
            let value_y = bounds.y + caption_h + 4.0;
            self.label(
                label,
                Box2::new(x, value_y, width, value_h),
                Ink::Primary,
                false,
            );

            let period = view.period.label();
            let name = if command == Command::Tokens {
                format!("{period}, {tokens}, {} tokens", usage.exact)
            } else {
                let amount = value
                    .replace('≈', "approximately")
                    .replace('$', "US dollars ");
                format!("{period}, {price}, {amount}")
            };
            self.button(bounds, command, name);
            bottom = bottom.max(bounds.y + height);
        }
        if !stacked {
            self.item(
                Box2::new(self.side + half, y, 1.0, bottom - y),
                Paint::Divider,
            );
        }
        self.height = self.height.max(bottom + 24.0);
        Ok(())
    }

    fn periods(&mut self, view: &View, text: &mut Text, y: f32) -> Result<f32> {
        // Reserve either weight before selecting so the group cannot jump
        // between a row and a column as the user presses the arrow keys.
        let width = (self.body() - 6.0) / 3.0;
        let mut height = 38.0_f32;
        let mut stacked = false;
        for period in Period::ALL {
            for style in [Style::Selected, Style::Period] {
                let label = text.measure(period.label(), style, None)?;
                stacked |= label.width + 16.0 > width;
                height = height.max(label.height + 16.0);
            }
        }

        if !stacked {
            self.item(self.row(y, height), Paint::Selector);
        }

        let segments = Period::ALL.map(|period| {
            let index = period.index() as f32;
            if stacked {
                let row = self.row(y + index * (height + 4.0), height);
                self.item(row, Paint::Selector);
                row
            } else {
                Box2::new(self.side + 3.0 + width * index, y, width, height)
            }
        });

        // A moving selection must remain above the tracks and below all labels.
        let selected = segments[view.period.index()];
        let thumb = if stacked {
            selected.inset(3.0)
        } else {
            Box2::new(selected.x, y + 3.0, width, height - 6.0)
        };
        self.item(thumb, Paint::Period(view.period));

        for (period, segment) in Period::ALL.into_iter().zip(segments) {
            let (style, ink) = if period == view.period {
                (Style::Selected, Ink::Selection)
            } else {
                (Style::Period, Ink::Unselected(period))
            };

            let label = text.measure(period.label(), style, None)?;
            self.label(label, segment, ink, true);
            self.button(segment, Command::Select(period), period.label());
        }
        Ok(if stacked { height * 3.0 + 8.0 } else { height })
    }
}

use super::{Box2, Ink, Layout, Paint, Result, Style, Symbol, Target, Text, View};
use crate::app::view::{Block, Service};
use crate::app::{Command, Page};
use crate::domain::period::Period;

// Keep the approximation sign with the currency. On very large amounts
// DirectWrite can wrap between groups without splitting a group of digits.
fn wrapped_amount(value: &str) -> String {
    value
        .replace("≈ ", "≈\u{a0}")
        .replace("< ", "<\u{a0}")
        .replace(',', ",\u{200b}")
}

impl Layout {
    pub(super) fn expanded(&mut self, view: &View, text: &mut Text) -> Result<()> {
        self.width = 376.0;
        self.height = if view.limits.len() == 2 { 400.0 } else { 336.0 };
        self.radius = 36.0;
        if view.page != Page::Summary {
            return self.details(view, text);
        }

        self.header(view, text)?;
        let mut y = 72.0;
        if let Some((_, bucket)) = &view.bucket {
            y += self.note(
                text,
                &format!("Limits · {bucket}"),
                y,
                Style::Body,
                Ink::Secondary,
            )? + 7.0;
        }
        if let Some(status) = &view.restriction {
            y += self.note(text, status, y, Style::Label, Ink::Primary)? + 8.0;
        }

        self.height += y - 72.0;
        if view.limits.is_empty() {
            y += self.note(text, &view.notice.title, y, Style::Header, Ink::Primary)? + 6.0;
            if !view.notice.body.is_empty() {
                y += self.note(text, &view.notice.body, y, Style::Body, Ink::Secondary)? + 12.0;
            }
            if let Some((command, label)) = view.notice.action {
                y += self.action(text, command, label, y, true)?;
            }
            self.height = self.height.max(y + 154.0);
        } else {
            self.meters(view, text, y - 72.0)?;
        }

        self.footer(view, text)
    }

    fn note(&mut self, text: &mut Text, body: &str, y: f32, style: Style, ink: Ink) -> Result<f32> {
        let label = text.measure(body, style, Some(324.0))?;
        let height = label.height.max(20.0);
        let bounds = Box2::new(26.0, y, 324.0, height);
        self.label(label, bounds, ink, false);
        self.targets.push(Target {
            bounds,
            command: None,
            name: body.into(),
            remaining: None,
        });
        Ok(height)
    }

    fn action(
        &mut self,
        text: &mut Text,
        command: Command,
        name: &str,
        y: f32,
        selected: bool,
    ) -> Result<f32> {
        let label = text.measure(name, Style::Button, Some(292.0))?;
        let height = (label.height + 16.0).max(38.0);
        let bounds = Box2::new(26.0, y, 324.0, height);
        let (paint, ink) = if selected {
            (Paint::Raised, Ink::Selection)
        } else {
            (Paint::Selector, Ink::Secondary)
        };
        self.item(bounds, paint);
        self.label(label, bounds, ink, true);
        self.button(bounds, command, name);
        Ok(height)
    }

    fn header(&mut self, view: &View, text: &mut Text) -> Result<()> {
        let mut account = "Account details".to_string();
        let width = if view.service == Service::ChatGpt {
            self.item(
                Box2::new(20.0, 20.0, 117.5, 36.0),
                Paint::Symbol(Symbol::Lockup),
            );
            account.push_str(" · ChatGPT");
            if let Some(plan) = &view.plan {
                account.push_str(&format!(" · {plan}"));
            }
            if view.sample {
                self.line(
                    text,
                    "Sample",
                    Style::Caption,
                    Box2::new(147.0, 20.0, 50.0, 36.0),
                    Ink::Secondary,
                )?;
            }
            117.5
        } else {
            self.item(
                Box2::new(26.0, 26.0, 24.0, 24.0),
                Paint::Symbol(Symbol::Icon),
            );
            self.line(
                text,
                view.service.label(),
                Style::Header,
                Box2::new(58.0, 20.0, 130.0, 36.0),
                Ink::Primary,
            )?;
            if view.service == Service::ApiKey {
                account.push_str(" · API key");
            }
            account.push_str(" · ");
            account.push_str(&view.notice.title);
            130.0
        };

        self.button(
            Box2::new(20.0, 20.0, width, 36.0),
            Command::Account,
            account,
        );
        self.drag = Box2::new(20.0 + width, 20.0, 300.0 - width, 36.0);
        let collapse = Box2::new(320.0, 20.0, 36.0, 36.0);
        self.item(collapse.inset(2.0), Paint::Raised);
        self.item(collapse.inset(10.0), Paint::Symbol(Symbol::Collapse));
        self.button(collapse, Command::Collapse, "Collapse");
        Ok(())
    }

    fn meters(&mut self, view: &View, text: &mut Text, mut shift: f32) -> Result<()> {
        let single = view.limits.len() == 1;
        let full = view.limits.iter().any(|l| l.remaining == Some(100));
        let mut column: f32 = match (single, full) {
            (false, false) => 138.0,
            (false, true) => 148.0,
            (true, false) => 144.0,
            (true, true) => 170.0,
        };

        let mut numbers = Vec::with_capacity(2);
        for limit in &view.limits {
            let value = limit
                .remaining
                .map_or_else(|| "—".into(), |n| format!("{n}%"));
            let style = if single { Style::Single } else { Style::Number };
            let number = text.measure(&value, style, None)?;
            column = column.max(36.0 + number.width);
            numbers.push(number);
        }

        for (i, (limit, number)) in view.limits.iter().zip(numbers).enumerate() {
            let (top, height, offset, bar, thickness) = if single {
                (76.0, 76.0, 18.0, 164.0, 8.0)
            } else {
                let top = 72.0 + i as f32 * 94.0;
                (top, 60.0, 12.0, top + 70.0, 6.0)
            };
            let top = top + shift;
            let mut bar = bar + shift;
            let wide = text.measure(&limit.label, Style::Label, None)?.width > 350.0 - column
                || text.measure(&limit.reset, Style::Caption, None)?.width > 333.0 - column;
            let (description, label_y) = if wide {
                let more = height + 5.0 - offset;
                shift += more;
                self.height += more;
                bar += more;
                (26.0, top + height + 5.0)
            } else {
                (column, top + offset)
            };
            self.label(
                number,
                Box2::new(26.0, top, column - 36.0, height),
                Ink::Primary,
                false,
            );
            self.line(
                text,
                &limit.label,
                Style::Label,
                Box2::new(description, label_y, 350.0 - description, 20.0),
                Ink::Primary,
            )?;
            self.item(
                Box2::new(description, label_y + 26.0, 12.0, 12.0),
                Paint::Symbol(Symbol::Clock),
            );
            self.line(
                text,
                &limit.reset,
                Style::Caption,
                Box2::new(
                    description + 17.0,
                    label_y + 23.0,
                    333.0 - description,
                    18.0,
                ),
                Ink::Secondary,
            )?;
            if let Some(remaining) = limit.remaining {
                self.item(
                    Box2::new(26.0, bar, 324.0, thickness),
                    Paint::Track(remaining, view.stale),
                );
            }

            self.targets.push(Target {
                bounds: Box2::new(26.0, top, 324.0, bar + thickness - top),
                command: None,
                name: limit.description(),
                remaining: limit.remaining,
            });
        }
        Ok(())
    }

    fn footer(&mut self, view: &View, text: &mut Text) -> Result<()> {
        let Some(usage) = &view.usage else {
            let notice = &view.local;
            let mut y = self.height - 124.0;
            y += self.note(text, &notice.title, y, Style::Header, Ink::Primary)? + 6.0;
            if !notice.body.is_empty() {
                y += self.note(text, &notice.body, y, Style::Body, Ink::Secondary)? + 12.0;
            }
            // Retry can service both sources. A repeated command would share
            // one automation ID and trap Tab on the first of two identical stops.
            if let Some((command, label)) = notice.action
                && !self
                    .targets
                    .iter()
                    .any(|target| target.command == Some(command))
            {
                y += self.action(text, command, label, y, true)?;
            }
            self.height = self.height.max(y + 24.0);
            return Ok(());
        };

        if !view.local.title.is_empty() {
            let y = self.height - 134.0;
            self.height +=
                self.note(text, &view.local.title, y, Style::Body, Ink::Secondary)? + 8.0;
        }
        let y = self.height - 134.0;
        self.item(Box2::new(26.0, y, 324.0, 38.0), Paint::Selector);
        let selected = 29.0 + 106.0 * view.period.index() as f32;
        self.item(Box2::new(selected, y + 3.0, 106.0, 32.0), Paint::Period);
        for period in Period::ALL {
            let segment = Box2::new(29.0 + 106.0 * period.index() as f32, y, 106.0, 38.0);
            let (style, ink) = if period == view.period {
                (Style::Selected, Ink::Selection)
            } else {
                (Style::Period, Ink::Secondary)
            };

            self.label(
                text.measure(period.label(), style, None)?,
                segment,
                ink,
                true,
            );
            self.button(segment, Command::Select(period), period.label());
        }

        let y = self.height - 76.0;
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
        let wide = text.measure(&usage.tokens, Style::Value, None)?.width > 138.0
            || text.measure(&usage.cost, Style::Value, None)?.width > 138.0;
        if wide {
            self.height += 68.0;
            self.item(Box2::new(26.0, y + 60.0, 324.0, 1.0), Paint::Divider);
        } else {
            self.item(Box2::new(188.0, y, 1.0, 52.0), Paint::Divider);
        }

        for (index, (caption, value, command)) in items.into_iter().enumerate() {
            let x = if index == 0 || wide { 26.0 } else { 212.0 };
            let y = if index == 0 || !wide { y } else { y + 68.0 };
            let width = if wide { 324.0 } else { 138.0 };
            self.line(
                text,
                caption,
                Style::Caption,
                Box2::new(x, y, width, 18.0),
                Ink::Secondary,
            )?;
            let label = if wide && text.measure(value, Style::Value, None)?.width > width {
                text.measure(&wrapped_amount(value), Style::Value, Some(width))?
            } else {
                text.measure(value, Style::Value, None)?
            };
            let height = label.height.max(30.0);
            self.label(
                label,
                Box2::new(x, y + 22.0, width, height),
                Ink::Primary,
                false,
            );
            if wide && height > 30.0 {
                self.height += height - 30.0;
            }
            let period = view.period.label();
            let name = if command == Command::Tokens {
                format!("{period}, {tokens}, {} tokens", usage.exact)
            } else {
                let amount = value
                    .replace('≈', "approximately")
                    .replace('$', "US dollars ");
                format!("{period}, {price}, {amount}")
            };
            let hit = if wide {
                Box2::new(26.0, y, 324.0, 22.0 + height)
            } else {
                Box2::new(26.0 + 162.0 * index as f32, y, 162.0, 52.0)
            };
            self.button(hit, command, name);
        }
        Ok(())
    }

    fn details(&mut self, view: &View, text: &mut Text) -> Result<()> {
        self.item(
            Box2::new(26.0, 30.0, 16.0, 16.0),
            Paint::Symbol(Symbol::Back),
        );
        let back = if view.page == Page::HistoryRemoval {
            "Cancel"
        } else {
            "Back"
        };
        self.line(
            text,
            back,
            Style::Button,
            Box2::new(46.0, 20.0, 64.0, 36.0),
            Ink::Secondary,
        )?;
        self.button(Box2::new(20.0, 20.0, 74.0, 36.0), Command::Back, back);
        self.drag = Box2::new(94.0, 20.0, 256.0, 36.0);

        let title = match view.page {
            Page::Usage => format!("Usage details · {}", view.period.label()),
            Page::HistoryConsent => "Local history".into(),
            Page::HistoryRemoval => "Clear local history?".into(),
            Page::Consent => "Connect to Codex".into(),
            Page::Activity => "Account activity".into(),
            _ => "Account details".into(),
        };
        let mut y = 66.0 + self.note(text, &title, 66.0, Style::Heading, Ink::Primary)? + 16.0;
        for block in &view.details {
            let section = match block {
                Block::Pair(label, _)
                    if view.page == Page::Usage && label == "Tokens · This PC" =>
                {
                    Some(Command::TokenSection)
                }
                Block::Pair(label, _)
                    if view.page == Page::Usage
                        && matches!(label.as_str(), "API equivalent" | "Partial estimate") =>
                {
                    Some(Command::PriceSection)
                }
                _ => None,
            };
            let (name, height) = match block {
                Block::Button(command, label) => {
                    let selected = match command {
                        Command::Bucket(i) => {
                            view.bucket.as_ref().is_some_and(|(active, _)| i == active)
                        }
                        _ => true,
                    };
                    y += self.action(text, *command, label, y, selected)? + 8.0;
                    continue;
                }
                Block::Text(body) => {
                    let label = text.measure(body, Style::Body, Some(324.0))?;
                    let height = label.height.max(20.0);
                    self.label(
                        label,
                        Box2::new(26.0, y, 324.0, height),
                        Ink::Secondary,
                        false,
                    );
                    (body.clone(), height)
                }
                Block::Pair(key, value) => {
                    let left = text.measure(key, Style::Body, Some(324.0))?;
                    let right = if value.contains('$') && value.len() > 25 {
                        text.measure(&wrapped_amount(value), Style::Button, Some(324.0))?
                    } else {
                        text.measure(value, Style::Button, Some(324.0))?
                    };
                    let separate = left.width + right.width + 12.0 > 324.0;
                    let above = left.height.max(24.0);
                    let (x, top) = if separate {
                        (26.0, above + 3.0)
                    } else {
                        (350.0 - right.width, 0.0)
                    };
                    let height = right.height.max(24.0);
                    self.label(
                        left,
                        Box2::new(26.0, y, 324.0, above),
                        Ink::Secondary,
                        false,
                    );
                    self.label(
                        right,
                        Box2::new(x, y + top, 350.0 - x, height),
                        Ink::Primary,
                        false,
                    );
                    let total = above.max(top + height) + 6.0;
                    self.item(Box2::new(26.0, y + total - 1.0, 324.0, 1.0), Paint::Divider);
                    (format!("{key}, {value}"), total)
                }
            };
            self.targets.push(Target {
                bounds: Box2::new(26.0, y, 324.0, height),
                name,
                remaining: None,
                command: section,
            });
            y += height + 12.0;
        }
        self.height = self.height.max(y + 12.0);
        Ok(())
    }
}

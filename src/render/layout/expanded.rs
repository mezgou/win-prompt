//! Measure the summary and inline pages in the same card. The horizontal
//! insets and header controls stay in DIP as the text grows.

mod details;
mod footer;
mod meters;

use windows::Win32::Foundation::E_BOUNDS;

use super::{Box2, Ink, Label, Layout, Paint, Result, Style, Symbol, Target, Text, View};
use crate::app::view::{Notice, Service};
use crate::app::{Command, Page};

impl Layout {
    pub(super) fn expanded(
        &mut self,
        view: &View,
        text: &mut Text,
        work: (f32, f32),
        provider_logo: bool,
    ) -> Result<()> {
        let mut preferred = 324.0 * text.scale();
        if let Some(usage) = &view.usage {
            for value in [&usage.cost, &usage.tokens] {
                preferred = preferred.max(text.measure(value, Style::Value, None)?.width);
            }
        }
        self.width = (preferred.ceil() + 52.0).min(work.0);
        self.height = if view.limits.len() == 2 { 400.0 } else { 336.0 };
        self.radius = 36.0;

        let number = if view.limits.len() == 1 {
            Style::Single
        } else {
            Style::Number
        };
        let digits = text.measure("100%", number, None)?.width;
        self.side = ((self.width - digits) / 2.0).clamp(16.0, 26.0);
        if self.body() <= 32.0 {
            return Err(E_BOUNDS.into());
        }

        if view.page == Page::Summary {
            self.header(view, text, provider_logo)?;
            self.summary(view, text)?;
        } else {
            self.details(view, text)?;
        }
        if self.viewport.top + 17.0 > work.1 {
            return Err(E_BOUNDS.into());
        }
        Ok(())
    }

    fn header(&mut self, view: &View, text: &mut Text, provider_logo: bool) -> Result<()> {
        let mut account = "Account details".to_string();
        let mut height = 36.0;
        let width = if view.service == Service::ChatGpt && provider_logo {
            self.item(
                Box2::new(20.0, 20.0, 117.5, 36.0),
                Paint::Symbol(Symbol::Lockup),
            );
            117.5
        } else {
            let title = text.measure(view.service.label(), Style::Header, None)?;
            height = (title.height + 8.0).max(36.0);
            let mut x = 26.0;
            if view.service != Service::ChatGpt && title.width + 58.0 + 120.0 <= self.width {
                self.item(
                    Box2::new(x, 20.0 + (height - 24.0) / 2.0, 24.0, 24.0),
                    Paint::Symbol(Symbol::Icon),
                );
                x += 32.0;
            }
            let width = title.width;
            self.label(
                title,
                Box2::new(x, 20.0, width, height),
                Ink::Primary,
                false,
            );
            x + width + 6.0 - 20.0
        };

        if view.service != Service::WinPrompt {
            account.push_str(" · ");
            account.push_str(view.service.label());
        }
        if view.service == Service::ChatGpt {
            if let Some(plan) = &view.plan {
                account.push_str(&format!(" · {plan}"));
            }
        } else {
            account.push_str(" · ");
            account.push_str(&view.notice.title);
        }

        let right = self.width - 56.0;
        self.button(
            Box2::new(20.0, 20.0, width, height),
            Command::Account,
            account,
        );
        self.drag = Box2::new(20.0 + width, 20.0, right - 20.0 - width, height);
        if self.drag.w <= 0.0 {
            return Err(E_BOUNDS.into());
        }
        let collapse = Box2::new(right, 20.0 + (height - 36.0) / 2.0, 36.0, 36.0);
        self.item(collapse.inset(2.0), Paint::Raised);
        self.item(collapse.inset(10.0), Paint::Symbol(Symbol::Collapse));
        self.button(collapse, Command::Collapse, "Collapse");

        self.viewport.top = 24.0 + height;
        if view.sample {
            let sample = text.measure("Sample", Style::Caption, None)?;
            let bounds = if sample.width + 18.0 <= self.drag.w {
                Box2::new(self.drag.x + 9.5, 20.0, sample.width, height)
            } else {
                let row = self.row(self.viewport.top, sample.height);
                self.viewport.top += sample.height + 4.0;
                row
            };
            self.label(sample, bounds, Ink::Secondary, false);
        }
        Ok(())
    }

    fn summary(&mut self, view: &View, text: &mut Text) -> Result<()> {
        let mut y = self.viewport.top + 12.0;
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

        let footer = if view.limits.is_empty() {
            let bottom = self.notice(text, &view.notice, y)?;
            (bottom + 20.0).max(y + 130.0)
        } else {
            self.meters(view, text, y)?
        };
        self.footer(view, text, footer)
    }

    fn notice(&mut self, text: &mut Text, notice: &Notice, mut y: f32) -> Result<f32> {
        y += self.note(text, &notice.title, y, Style::Header, Ink::Primary)? + 6.0;
        if !notice.body.is_empty() {
            y += self.note(text, &notice.body, y, Style::Body, Ink::Secondary)? + 12.0;
        }
        // A shared Retry command must have a single tab stop and automation ID.
        if let Some((command, label)) = notice.action
            && !self
                .targets
                .iter()
                .any(|target| target.command == Some(command))
        {
            y += self.action(text, command, label, y, true)?;
        }
        Ok(y)
    }

    fn note(&mut self, text: &mut Text, body: &str, y: f32, style: Style, ink: Ink) -> Result<f32> {
        let label = text.measure(body, style, Some(self.body()))?;
        let height = label.height.max(20.0);
        let bounds = self.row(y, height);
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
        let label = text.measure(name, Style::Action, Some(self.body() - 32.0))?;
        let height = (label.height + 16.0).max(38.0);
        let bounds = self.row(y, height);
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
}

// Keep the approximation sign with the currency. Expose a soft wrap point
// after each thousands separator only when a whole amount cannot fit.
fn amount(text: &mut Text, value: &str, style: Style, width: f32) -> Result<Label> {
    let label = text.measure(value, style, None)?;
    if label.width <= width {
        return Ok(label);
    }
    let wrapped = value
        .replace("≈ ", "≈\u{a0}")
        .replace("< ", "<\u{a0}")
        .replace(',', ",\u{200b}");
    text.measure(&wrapped, style, Some(width))
}

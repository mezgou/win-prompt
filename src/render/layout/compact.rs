use super::{Box2, Ink, Layout, Paint, Result, Style, Symbol, Text, View};
use crate::app::Command;

impl Layout {
    pub(super) fn compact(&mut self, view: &View, text: &mut Text) -> Result<()> {
        let dual = view.limits.len() == 2;
        self.height = 60.0;
        self.radius = 30.0;
        let mut width: f32 = if dual { 368.0 } else { 336.0 };
        let mut api: f32 = if dual { 242.0 } else { 192.0 };

        if view.chatgpt {
            self.item(
                Box2::new(8.0, if view.sample { 0.0 } else { 6.0 }, 48.0, 48.0),
                Paint::Symbol(Symbol::Blossom),
            );
            if view.sample {
                self.line(
                    text,
                    "Sample",
                    Style::Caption,
                    Box2::new(11.0, 36.0, 56.0, 16.0),
                    Ink::Secondary,
                )?;
            }
        } else {
            self.item(
                Box2::new(20.0, 18.0, 24.0, 24.0),
                Paint::Symbol(Symbol::Icon),
            );
        }

        let label = if let Some((_, bucket)) = &view.bucket {
            let short: String = bucket.chars().take(12).collect();
            if short.len() < bucket.len() {
                format!("{short}…")
            } else {
                short
            }
        } else if view.chatgpt {
            "ChatGPT".to_owned()
        } else {
            "WinPrompt".to_owned()
        };
        let mut start = 64.0;
        if view.stale || view.restriction.is_some() {
            let state = if view.stale { "Stale" } else { "Restricted" };
            let caption = if view.bucket.is_some() {
                &label
            } else {
                "Limits"
            };
            api = api.max(self.stack(text, 72.0, caption, state)? + 8.0);
        } else if view.limits.is_empty() {
            let value = &view.notice.compact;
            api = api.max(self.stack(text, 64.0, &label, value)? + 8.0);
        } else {
            if view.bucket.is_some() {
                start = self.stack(text, start, "Limits", &label)? + 12.0;
            }
            let mut next = start;
            for (i, limit) in view.limits.iter().enumerate() {
                let x = if dual { 72.0 + 82.0 * i as f32 } else { 84.0 };
                let x = x.max(next);
                let mut label_x = x;
                let value = if let Some(percent) = limit.remaining {
                    self.item(Box2::new(x, 20.0, 20.0, 20.0), Paint::Ring(percent));
                    label_x += 28.0;
                    format!("{percent}%")
                } else {
                    "—".into()
                };
                next = self.stack(text, label_x, &limit.short, &value)? + 8.0;
            }
            api = api.max(next);
        }

        let estimate = match &view.usage {
            Some(u) if u.partial => "Partial",
            Some(u) => &u.cost,
            None => "—",
        };
        let right = self.stack(text, api, view.period.caption(), estimate)?;
        width = width.max((right + 44.0).ceil());
        self.item(
            Box2::new(width - 36.0, 22.0, 16.0, 16.0),
            Paint::Symbol(Symbol::Open),
        );

        self.width = width;
        self.drag = Box2::new(0.0, 0.0, width, self.height);
        self.button(
            self.drag,
            Command::Open,
            format!("Open WinPrompt\n{}", view.description()),
        );
        Ok(())
    }

    fn stack(&mut self, text: &mut Text, x: f32, caption: &str, value: &str) -> Result<f32> {
        let caption = text.measure(caption, Style::Caption, None)?;
        let value = text.measure(value, Style::Button, None)?;
        let width = caption.width.max(value.width);

        self.label(
            caption,
            Box2::new(x, 12.5, width, 16.0),
            Ink::Secondary,
            false,
        );
        self.label(value, Box2::new(x, 28.5, width, 19.0), Ink::Primary, false);
        Ok(x + width)
    }
}

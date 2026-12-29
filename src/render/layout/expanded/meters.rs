use super::super::Meter;
use super::{Box2, E_BOUNDS, Ink, Layout, Paint, Result, Style, Symbol, Target, Text, View};

impl Layout {
    /// Use one descriptive column for the entire group, or stack the entire
    /// group. A reset changing length must never push a neighbouring label.
    pub(super) fn meters(&mut self, view: &View, text: &mut Text, mut top: f32) -> Result<f32> {
        let scale = text.scale();
        let single = view.limits.len() == 1;
        let full = view.limits.iter().any(|l| l.remaining == Some(100));
        let nominal = match (single, full) {
            (false, false) => 112.0,
            (false, true) => 122.0,
            (true, false) => 118.0,
            (true, true) => 144.0,
        };

        let mut column = nominal * scale;
        let mut description = 0.0_f32;
        let mut rows = Vec::with_capacity(view.limits.len());
        for limit in &view.limits {
            let value = limit
                .remaining
                .map_or_else(|| "—".into(), |n| format!("{n}%"));
            let style = if single { Style::Single } else { Style::Number };
            let mut number = text.measure(&value, style, None)?;
            if single && number.width > self.width - 20.0 {
                // Drop only the extra emphasis of a single limit. Keep the
                // normal figure style at the full Windows text scale.
                number = text.measure(&value, Style::Number, None)?;
            }
            if number.width > self.width - 20.0 {
                return Err(E_BOUNDS.into());
            }
            column = column.max(number.width + 10.0);
            let name = text.measure(&limit.label, Style::Label, Some(self.body()))?;
            let reset = text.measure(&limit.reset, Style::Caption, Some(self.body() - 17.0))?;
            description = description.max(name.width).max(17.0 + reset.width);
            rows.push((limit, number, name, reset));
        }

        let stacked = column + description > self.body()
            || rows
                .iter()
                .any(|(_, _, name, reset)| name.lines > 1 || reset.lines > 1);
        let x = if stacked {
            self.side
        } else {
            self.side + column
        };
        let width = self.width - self.side - x;
        let (height, offset, gap, thickness) = if single {
            top += 4.0;
            (76.0 * scale, 18.0 * scale, 12.0, 8.0)
        } else {
            (60.0 * scale, 12.0 * scale, 10.0, 6.0)
        };

        for (limit, number, name, reset) in rows {
            let mut value = self.row(top, height);
            value.x = value.x.min((self.width - number.width) / 2.0);
            self.label(number, value, Ink::Primary, false);

            let label_y = if stacked {
                top + height + 5.0
            } else {
                top + offset
            };
            let label_h = name.height.max(20.0 * scale);
            self.label(
                name,
                Box2::new(x, label_y, width, label_h),
                Ink::Primary,
                false,
            );

            let reset_y = label_y + label_h + 3.0;
            let reset_h = reset.height.max(18.0 * scale);
            self.item(
                Box2::new(x, reset_y + (reset_h - 12.0) / 2.0, 12.0, 12.0),
                Paint::Symbol(Symbol::Clock),
            );
            self.label(
                reset,
                Box2::new(x + 17.0, reset_y, width - 17.0, reset_h),
                Ink::Secondary,
                false,
            );

            let bar = (top + height + gap).max(reset_y + reset_h + 8.0);
            if let Some(meter) = Meter::new(limit) {
                self.item(self.row(bar, thickness), Paint::Track(meter, view.stale));
            }
            let bottom = bar + thickness;
            self.targets.push(Target {
                bounds: self.row(top, bottom - top),
                command: None,
                name: limit.description(),
                remaining: limit.remaining,
            });
            top = bottom + 18.0;
        }
        Ok(top + if single { 12.0 } else { 6.0 })
    }
}

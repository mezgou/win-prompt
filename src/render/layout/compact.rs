//! Prefer the reference coordinates. If the measured groups need more room,
//! remove decorative artwork, widen, and finally balance across two rows.

use windows::Win32::Foundation::E_BOUNDS;

use super::{Box2, Ink, Label, Layout, Meter, Paint, Result, Style, Symbol, Text, View};
use crate::app::Command;
use crate::app::view::Service;

struct Group {
    nominal: f32,
    ring: Option<Meter>,
    caption: Option<Label>,
    value: Label,
}

impl Group {
    fn new(text: &mut Text, nominal: f32, caption: &str, value: &str) -> Result<Self> {
        Ok(Self {
            nominal,
            ring: None,
            caption: Some(text.measure(caption, Style::Caption, None)?),
            value: text.measure(value, Style::Button, None)?,
        })
    }

    fn width(&self) -> f32 {
        let caption = self.caption.as_ref().map_or(0.0, |label| label.width);
        self.value.width.max(caption) + if self.ring.is_some() { 28.0 } else { 0.0 }
    }
}

fn span(groups: &[Group]) -> f32 {
    groups.iter().map(Group::width).sum::<f32>() + groups.len().saturating_sub(1) as f32 * 8.0
}

// A ring occupies only the middle 20 DIP of a row. Its text starts 28 DIP
// later, so both can fit inside a circular end even when a full box cannot.
fn margins(first: &Group, height: f32, row: f32, pad: f32) -> (f32, f32) {
    let inset = |y: f32| (height / 2.0 - (y * (height - y)).sqrt() + 1.0).max(20.0);
    let full = inset(pad);
    let left = if first.ring.is_some() {
        inset(pad + (row - 20.0) / 2.0).max(full - 28.0)
    } else if first.caption.is_none() {
        inset(pad + (row - first.value.height) / 2.0)
    } else {
        full
    };
    (left, full.max(44.0))
}

fn groups(view: &View, text: &mut Text) -> Result<Vec<Group>> {
    let dual = view.limits.len() == 2;
    let mut groups = Vec::with_capacity(4);
    let source = view.bucket.as_ref().map(|(_, name)| name.as_str());
    let source_width = Some(96.0 * text.scale());

    if view.stale || view.restriction.is_some() || view.limits.is_empty() {
        let (nominal, title, state) = if view.stale {
            (72.0, "Limits", "Stale")
        } else if view.restriction.is_some() {
            (72.0, "Limits", "Restricted")
        } else if view.balance.is_some() {
            (64.0, "Credits", view.notice.compact.as_str())
        } else {
            (64.0, view.service.label(), view.notice.compact.as_str())
        };
        let caption = match source {
            Some(name) => text.measure(name, Style::SourceCaption, source_width)?,
            None => text.measure(title, Style::Caption, None)?,
        };
        groups.push(Group {
            nominal,
            ring: None,
            caption: Some(caption),
            value: text.measure(state, Style::Button, None)?,
        });
    } else {
        if let Some(source) = source {
            groups.push(Group {
                nominal: 64.0,
                ring: None,
                caption: Some(text.measure("Limits", Style::Caption, None)?),
                value: text.measure(source, Style::Source, source_width)?,
            });
        }
        for (index, limit) in view.limits.iter().enumerate() {
            let x = if view.compact_api && !dual {
                84.0
            } else {
                72.0 + 82.0 * index as f32
            };
            let value = limit
                .remaining
                .map_or_else(|| "—".into(), |n| format!("{n}%"));
            let mut group = Group::new(text, x, &limit.short, &value)?;
            group.ring = Meter::new(limit);
            groups.push(group);
        }
    }

    if view.compact_api {
        let estimate = match &view.usage {
            Some(usage) if usage.partial => "Partial",
            Some(usage) => &usage.cost,
            None => "—",
        };
        let api = if dual { 242.0 } else { 192.0 };
        groups.push(Group::new(text, api, view.period.caption(), estimate)?);
    }
    Ok(groups)
}

impl Layout {
    pub(super) fn compact(
        &mut self,
        view: &View,
        text: &mut Text,
        work: (f32, f32),
        provider_logo: bool,
    ) -> Result<()> {
        let scale = text.scale();
        let mut groups = groups(view, text)?;
        let width = match (view.compact_api, view.limits.len() == 2) {
            (false, false) => 200.0,
            (false, true) => 272.0,
            (true, false) => 336.0,
            (true, true) => 368.0,
        };
        self.width = work.0.min(width);
        self.height = (35.0 * scale + 24.0).max(60.0).min(work.1);

        let end = groups.iter().fold(0.0_f32, |next, group| {
            group.nominal.max(next) + group.width() + 8.0
        });
        let artwork = view.service != Service::ChatGpt || provider_logo;
        if artwork
            && end + 36.0 <= self.width
            && self.height >= 60.0
            && (!view.sample || scale == 1.0)
        {
            self.mark(view, text)?;
            let mut next = 0.0;
            for group in groups {
                let x = group.nominal.max(next);
                next = x + group.width() + 8.0;
                self.stack(group, x, self.height / 2.0, scale);
            }
        } else {
            if view.sample {
                groups.insert(
                    0,
                    Group {
                        nominal: 0.0,
                        ring: None,
                        caption: None,
                        value: text.measure("Sample", Style::Caption, None)?,
                    },
                );
            }
            self.reflow(view, text, groups, work)?;
        }

        self.radius = self.height / 2.0;
        self.item(
            Box2::new(self.width - 36.0, self.radius - 8.0, 16.0, 16.0),
            Paint::Symbol(Symbol::Open),
        );
        self.drag = Box2::new(0.0, 0.0, self.width, self.height);
        self.button(
            self.drag,
            Command::Open,
            format!("Open WinPrompt\n{}", view.description()),
        );
        Ok(())
    }

    fn mark(&mut self, view: &View, text: &mut Text) -> Result<()> {
        let mid = self.height / 2.0;
        if view.service == Service::ChatGpt {
            self.item(
                Box2::new(8.0, if view.sample { 0.0 } else { mid - 24.0 }, 48.0, 48.0),
                Paint::Symbol(Symbol::Blossom),
            );
            if view.sample {
                self.label(
                    text.measure("Sample", Style::Caption, None)?,
                    Box2::new(11.0, 36.0, 56.0, 16.0),
                    Ink::Secondary,
                    false,
                );
            }
        } else {
            self.item(
                Box2::new(20.0, mid - 12.0, 24.0, 24.0),
                Paint::Symbol(Symbol::Icon),
            );
        }
        Ok(())
    }

    fn reflow(
        &mut self,
        view: &View,
        text: &mut Text,
        mut groups: Vec<Group>,
        work: (f32, f32),
    ) -> Result<()> {
        let scale = text.scale();
        let row = 35.0 * scale;
        if self.height < row + 8.0 {
            return Err(E_BOUNDS.into());
        }

        let required = span(&groups) + 64.0;
        if required <= work.0 {
            self.width = self.width.max(required.ceil()).min(work.0);
            self.spread(groups, self.height / 2.0, (20.0, 44.0), scale);
            return Ok(());
        }

        self.width = work.0;
        let height = (2.0 * row + 32.0).min(work.1).min(self.width);
        let pad = (height - 2.0 * row - 8.0) / 2.0;
        if pad >= 8.0 {
            // Separate the optional estimate before rearranging the quota groups.
            // A limit must never be shortened to "Details" or treated as a source.
            let count = groups.len() - usize::from(view.compact_api);
            let (limits, estimate) = groups.split_at_mut(count);
            if (view.sample || view.bucket.is_some()) && limits.len() >= 2 {
                limits.rotate_left(1);
            }
            let required = |row_groups: &[Group]| {
                let (left, right) = margins(&row_groups[0], height, row, pad);
                left + span(row_groups) + right
            };
            if let Some(api) = estimate.first_mut()
                && required(std::slice::from_ref(api)) > self.width
            {
                // An amount wider than the whole row cannot be abbreviated
                // without losing digits. Opening shows the unabridged amount.
                api.value = text.measure("Details", Style::Button, None)?;
            }

            // Keep the windows together and trim only the descriptive identifier.
            if let Some((_, name)) = &view.bucket
                && !view.sample
                && limits.len() >= 2
                && let Some(source) = limits.last_mut()
            {
                let space = self.width - estimate.first().map_or(0.0, |api| api.width() + 8.0);
                let (left, right) = margins(source, height, row, pad);
                let remaining = space - left - right;
                if remaining < source.width() {
                    if source
                        .caption
                        .as_ref()
                        .is_some_and(|c| c.width <= remaining)
                    {
                        source.value = text.measure(name, Style::Source, Some(remaining))?;
                    } else {
                        source.caption = None;
                        let (left, right) = margins(source, height, row, pad);
                        let width = (space - left - right).max(16.0 * scale);
                        source.value = text.measure(name, Style::SourceCaption, Some(width))?;
                    }
                }
            }

            let split = (1..groups.len())
                .map(|i| (i, required(&groups[..i]).max(required(&groups[i..]))))
                .filter(|&(_, width)| width <= self.width)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((at, _)) = split {
                let bottom = groups.split_off(at);
                self.height = height;
                let top_margins = margins(&groups[0], height, row, pad);
                let bottom_margins = margins(&bottom[0], height, row, pad);
                self.spread(groups, pad + row / 2.0, top_margins, scale);
                self.spread(bottom, height - pad - row / 2.0, bottom_margins, scale);
                return Ok(());
            }
        }

        // A very small work area may only fit an invitation to open the widget.
        let source = if view.sample {
            "Sample"
        } else if view.stale {
            "Limits · Stale"
        } else if view.restriction.is_some() {
            "Restricted"
        } else {
            "Open limits"
        };
        let caption = if view.compact_api {
            view.period.caption()
        } else {
            "WinPrompt"
        };
        let open = Group::new(text, 0.0, caption, source)?;
        if open.width() + 64.0 > self.width {
            return Err(E_BOUNDS.into());
        }
        self.spread(vec![open], self.height / 2.0, (20.0, 44.0), scale);
        Ok(())
    }

    fn spread(&mut self, groups: Vec<Group>, mid: f32, edges: (f32, f32), scale: f32) {
        let spare = self.width - edges.0 - edges.1 - span(&groups);
        let extra = (spare / (groups.len() + 1) as f32).max(0.0);
        let mut x = edges.0 + extra;
        for group in groups {
            let next = x + group.width() + 8.0 + extra;
            self.stack(group, x, mid, scale);
            x = next;
        }
    }

    fn stack(&mut self, group: Group, mut x: f32, mid: f32, scale: f32) {
        let width = group.width();
        if let Some(meter) = group.ring {
            self.item(Box2::new(x, mid - 10.0, 20.0, 20.0), Paint::Ring(meter));
            x += 28.0;
        }
        if let Some(caption) = group.caption {
            let y = mid - 17.5 * scale;
            self.label(
                caption,
                Box2::new(x, y, width, 16.0 * scale),
                Ink::Secondary,
                false,
            );
            self.label(
                group.value,
                Box2::new(x, y + 16.0 * scale, width, 19.0 * scale),
                Ink::Primary,
                false,
            );
        } else {
            self.label(
                group.value,
                Box2::new(x, mid - 8.0 * scale, width, 16.0 * scale),
                Ink::Secondary,
                false,
            );
        }
    }
}

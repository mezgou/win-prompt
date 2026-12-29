//! Project only public summary fields. Consent, diagnostics and details may
//! contain private text and never belong in the shell or the Compact button.

use super::{Form, Limit, Service, View};

// NOTIFYICONDATAW::szTip reserves one of its 128 UTF-16 units for NUL.
const TRAY_UNITS: usize = 127;

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

impl View {
    fn title(&self) -> String {
        let mut title = String::from("WinPrompt");
        if self.sample {
            title.push_str(" · Sample");
        }
        if self.service != Service::WinPrompt {
            title.push_str(" · ");
            title.push_str(self.service.label());
        }
        title
    }

    fn local_summary(&self) -> String {
        if let Some(usage) = &self.usage {
            let qualifier = if usage.partial { "Partial · " } else { "" };
            format!("{} · {qualifier}{}", self.period.caption(), usage.cost)
        } else {
            self.local.title.clone()
        }
    }

    pub(crate) fn description(&self) -> String {
        let mut parts = vec![self.title()];
        if let Some((index, name)) = &self.bucket {
            parts.push(format!("Limits #{} · {name}", index + 1));
        }
        if self.stale {
            parts.push("Limits · Stale".into());
        }
        if let Some(status) = &self.restriction {
            parts.push(status.clone());
        }
        if self.limits.is_empty() {
            parts.push(self.balance.as_ref().unwrap_or(&self.notice.title).clone());
        }
        parts.extend(self.limits.iter().map(Limit::description));
        if self.usage.is_some() || !self.local.title.is_empty() {
            parts.push(self.local_summary());
        }
        parts.join("\n")
    }

    pub(crate) fn tray_summary(&self) -> String {
        let mut title = if self.sample {
            "WinPrompt · Sample".into()
        } else if self.form == Form::Hidden && (!self.limits.is_empty() || self.balance.is_some()) {
            "WinPrompt · Last known".into()
        } else {
            self.title()
        };
        if self.stale {
            title.push_str(" · Stale");
        }
        let mut selection = self.bucket.as_ref().map_or_else(String::new, |(index, _)| {
            format!(" · Limits #{}", index + 1)
        });
        let mut restriction = self
            .restriction
            .as_ref()
            .map_or_else(String::new, |_| "\nRestricted".into());

        // The two service slots have short labels derived from durations or
        // slot names. Reserve both values before adding optional fields.
        let mut rows: Vec<_> = self
            .limits
            .iter()
            .map(|limit| match limit.remaining {
                Some(n) => format!("\n{} {n}% left", limit.short),
                None => format!("\n{} —", limit.short),
            })
            .collect();
        let mut used = units(&title)
            + units(&selection)
            + units(&restriction)
            + rows.iter().map(|row| units(row)).sum::<usize>();
        if used > TRAY_UNITS {
            return format!("{title}{selection}{restriction}\nSee Account details");
        }

        // Spend the remaining space on whole facts in priority order, while
        // keeping each reset on its own row and the source in the heading.
        let mut replace = |part: &mut String, candidate: String| {
            let next = used - units(part) + units(&candidate);
            if next <= TRAY_UNITS {
                *part = candidate;
                used = next;
            }
        };
        if rows.is_empty() {
            let mut fact = String::new();
            if let Some(balance) = &self.balance {
                replace(&mut fact, "\nCredits · See Account details".into());
                replace(&mut fact, format!("\n{balance}"));
            } else {
                replace(&mut fact, format!("\n{}", self.notice.title));
            }
            rows.push(fact);
        }
        for (row, limit) in rows.iter_mut().zip(&self.limits) {
            let with_reset = format!("{row} · {}", limit.reset);
            replace(row, with_reset);
        }
        if let Some(status) = &self.restriction {
            replace(&mut restriction, format!("\n{status}"));
        }
        let mut local = String::new();
        if let Some(usage) = &self.usage {
            if usage.partial {
                replace(&mut local, format!("\n{} · Partial", self.period.caption()));
            }
            replace(&mut local, format!("\n{}", self.local_summary()));
        }
        if let Some((index, name)) = &self.bucket {
            replace(&mut selection, format!(" · #{} {name}", index + 1));
        }
        if self.usage.is_none() && !self.local.title.is_empty() {
            replace(&mut local, format!("\n{}", self.local.title));
        }
        format!("{title}{selection}{restriction}{}{local}", rows.concat())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppState;
    use crate::app::view::Sample;

    #[test]
    fn selection_is_whole_at_the_utf16_boundary_or_identified_by_its_position() {
        let mut view = View::new(&AppState::new(Some(Sample::Standard), false));
        view.usage = None;
        let room = TRAY_UNITS - units(&view.tray_summary()) - units(" · #2 🕓");
        let name = format!("{}🕓", "x".repeat(room));
        view.bucket = Some((1, name.clone()));
        let exact = view.tray_summary();
        assert_eq!(units(&exact), TRAY_UNITS);
        assert!(exact.contains(&name));

        view.bucket = Some((1, format!("{name}x")));
        let short = view.tray_summary();
        assert!(units(&short) <= TRAY_UNITS);
        assert!(short.contains("Limits #2") && !short.contains('x'));
        assert!(view.description().contains(&format!("{name}x")));
    }

    #[test]
    fn even_the_largest_service_labels_leave_room_for_both_values_and_status() {
        let mut view = View::new(&AppState::new(Some(Sample::Full), true));
        view.sample = false;
        view.stale = true;
        view.restriction = Some("Spending limit reached".into());
        view.bucket = Some((255, "🕓".repeat(256)));
        for (index, limit) in view.limits.iter_mut().enumerate() {
            limit.short = format!("{}m", i64::MAX - index as i64);
        }
        let tray = view.tray_summary();
        assert!(units(&tray) <= TRAY_UNITS);
        assert!(
            tray.contains("Limits #256") && tray.contains("Stale") && tray.contains("Restricted")
        );
        for limit in &view.limits {
            assert!(tray.contains(&format!("{} 100% left", limit.short)));
        }
    }

    #[test]
    fn stale_and_unavailable_limits_do_not_become_a_fresh_zero() {
        let mut view = View::new(&AppState::new(Some(Sample::Stale), false));
        view.limits[0].remaining = None;
        let short = view.tray_summary();
        assert!(short.contains("5h —") && short.contains("Week 38% left"));
        let full = view.description();
        assert!(full.contains("5-hour limit, unavailable"));
        for text in [short, full] {
            assert!(text.contains("Stale") && text.contains("Last updated 10:42 AM"));
            assert!(!text.contains("0%") && !text.contains("0 percent"));
        }
    }
}

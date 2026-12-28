//! English copy shared by drawing, tooltips and accessibility.

mod account;
mod allowance;
mod history;
mod usage;

use super::{AppState, Command, Page};
use crate::domain::period::Period;

const RELOAD: (Command, &str) = (Command::ReloadPreferences, "Reload settings…");
const RETRY_SAVE: (Command, &str) = (Command::RetryPreferences, "Retry saving settings");

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Sample {
    #[default]
    Standard,
    Weekly,
    Low,
    Full,
    Partial,
    Stale,
}

impl Sample {
    pub(crate) fn from_name(name: Option<&str>) -> Self {
        match name {
            Some("weekly") => Self::Weekly,
            Some("low") => Self::Low,
            Some("full") => Self::Full,
            Some("partial") => Self::Partial,
            Some("stale") => Self::Stale,
            _ => Self::Standard,
        }
    }
}

impl Period {
    pub(crate) fn label(self) -> &'static str {
        ["Today", "7 days", "This month"][self.index()]
    }

    pub(crate) fn caption(self) -> &'static str {
        ["API · Today", "API · 7 days", "API · Month"][self.index()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Service {
    WinPrompt,
    ChatGpt,
    ApiKey,
}

impl Service {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::WinPrompt => "WinPrompt",
            Self::ChatGpt => "ChatGPT",
            Self::ApiKey => "API key",
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Limit {
    pub(crate) label: String,
    pub(crate) short: String,
    pub(crate) remaining: Option<u8>,
    pub(crate) reset: String,
}

impl Limit {
    pub(crate) fn description(&self) -> String {
        match self.remaining {
            Some(amount) => format!("{}, {amount} percent remaining. {}", self.label, self.reset),
            None => format!("{}, unavailable. {}", self.label, self.reset),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Usage {
    pub(crate) tokens: String,
    pub(crate) exact: String,
    pub(crate) cost: String,
    pub(crate) partial: bool,
    pub(crate) incomplete: bool,
}

#[derive(Clone, PartialEq)]
pub(crate) enum Block {
    Text(String),
    Pair(String, String),
    Button(Command, String),
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Notice {
    pub(crate) title: String,
    pub(crate) compact: String,
    pub(crate) body: String,
    pub(crate) action: Option<(Command, &'static str)>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct View {
    pub(crate) compact: bool,
    pub(crate) sample: bool,
    pub(crate) stale: bool,
    pub(crate) service: Service,
    pub(crate) notice: Notice,
    pub(crate) local: Notice,
    pub(crate) bucket: Option<(usize, String)>,
    pub(crate) restriction: Option<String>,
    pub(crate) plan: Option<String>,
    pub(crate) limits: Vec<Limit>,
    pub(crate) period: Period,
    pub(crate) usage: Option<Usage>,
    pub(crate) page: Page,
    pub(crate) page_index: usize,
    pub(crate) details: Vec<Block>,
    pub(crate) focus: Option<Command>,
}

impl View {
    pub(crate) fn new(state: &AppState) -> Self {
        let period = state.prefs.period;
        let mut view = Self {
            compact: state.presentation().form == super::Form::Compact,
            sample: state.sample.is_some(),
            stale: false,
            service: Service::WinPrompt,
            notice: Notice::default(),
            local: Notice::default(),
            bucket: None,
            restriction: None,
            plan: None,
            limits: Vec::new(),
            period,
            usage: None,
            page: state.page,
            page_index: match state.page {
                Page::Activity => state.connection.activity_page,
                Page::Account => state.connection.bucket_page,
                _ => 0,
            },
            details: Vec::new(),
            focus: state.focus,
        };
        if let Some(sample) = state.sample {
            view.populate_sample(sample);
        } else {
            view.account(state);
            view.history(state);
        }
        view
    }

    // Only the form and focus may change while the outgoing summary is kept
    // for a fade. Never animate through a replacement account or new totals.
    pub(crate) fn changes_form(&self, other: &Self) -> bool {
        self.page == Page::Summary
            && other.page == Page::Summary
            && self.compact != other.compact
            && self.sample == other.sample
            && self.stale == other.stale
            && self.service == other.service
            && self.notice == other.notice
            && self.local == other.local
            && self.bucket == other.bucket
            && self.restriction == other.restriction
            && self.plan == other.plan
            && self.limits == other.limits
            && self.period == other.period
            && self.usage == other.usage
    }

    fn populate_sample(&mut self, sample: Sample) {
        use Block::*;

        self.service = Service::ChatGpt;
        let weekly = sample == Sample::Weekly;
        let partial = sample == Sample::Partial;
        self.stale = sample == Sample::Stale;
        let plan = if weekly { "Pro" } else { "Plus" };
        self.plan = Some(plan.into());
        let values = match sample {
            Sample::Low => [17, 4],
            Sample::Full => [100, 100],
            _ => [74, 38],
        };

        for (index, (label, short, time)) in [
            ("5-hour limit", "5h", "2h 43m"),
            ("Weekly limit", "Week", "3d 12h"),
        ]
        .into_iter()
        .enumerate()
        .skip(usize::from(weekly))
        {
            self.limits.push(Limit {
                label: label.into(),
                short: short.into(),
                remaining: Some(values[index]),
                reset: if self.stale {
                    "Last updated 10:42 AM".into()
                } else {
                    format!("Resets in {time}")
                },
            });
        }

        let (tokens, exact, total, subtotal, priced) = [
            ("1.24M", "1,240,000", "12.84", "9.15", "900,000"),
            ("6.83M", "6,830,000", "70.15", "52.74", "5,000,000"),
            ("21.48M", "21,480,000", "216.09", "178.26", "17,800,000"),
        ][self.period.index()];
        let cost = format!("≈ ${}", if partial { subtotal } else { total });
        self.usage = Some(Usage {
            tokens: tokens.into(),
            exact: exact.into(),
            cost: cost.clone(),
            partial,
            incomplete: false,
        });

        if self.page == Page::Account {
            self.details.push(Pair("Plan".into(), plan.into()));
            for limit in &self.limits {
                self.details.push(Text(limit.description()));
            }
        } else if self.page == Page::Usage {
            self.details
                .push(Pair("Tokens · This PC".into(), format!("{exact} tokens")));
            let label = if partial {
                "Partial estimate"
            } else {
                "API equivalent"
            };
            self.details.push(Pair(label.into(), cost));
            if partial {
                self.details
                    .push(Text(format!("Priced {priced} of {exact} tokens.")));
            }
            self.details.push(Text(
                "Estimated at standard API text rates. Your actual charges may differ.".into(),
            ));
        }
        self.details.push(Text(
            "Sample data only. No account or history is accessed.".into(),
        ));
    }

    // Exclude changing reset times, private paths and identity fields from announcements.
    pub(crate) fn announcement(&self) -> Option<String> {
        if self.sample {
            return None;
        }
        let limits = if let Some(message) = &self.restriction {
            message
        } else if self.stale {
            "Limits may be out of date"
        } else if self.limits.is_empty() {
            &self.notice.title
        } else {
            "Limits available"
        };
        let local = if !self.local.title.is_empty() {
            &self.local.title
        } else if self.usage.as_ref().is_some_and(|u| u.partial) {
            "Partial estimate"
        } else {
            "Local history available"
        };
        Some(format!("{limits}. {local}"))
    }

    pub(crate) fn description(&self) -> String {
        let mut title = String::from("WinPrompt");
        if self.sample {
            title.push_str(" · Sample");
        }
        if self.service != Service::WinPrompt {
            title.push_str(" · ");
            title.push_str(self.service.label());
        }

        let mut parts = vec![title];
        if let Some((_, name)) = &self.bucket {
            parts.push(format!("Limits · {name}"));
        }
        if let Some(status) = &self.restriction {
            parts.push(status.clone());
        }
        if self.limits.is_empty() {
            parts.push(self.notice.title.clone());
        } else if self.stale {
            parts.push("Limits · Stale".into());
        }
        parts.extend(self.limits.iter().map(Limit::description));
        if let Some(usage) = &self.usage {
            let cost = if usage.partial {
                "Partial"
            } else {
                usage.cost.as_str()
            };
            parts.push(format!("{} · {cost}", self.period.caption()));
        } else if !self.local.title.is_empty() {
            parts.push(self.local.title.clone());
        }
        parts.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::preferences::{Operation, Outcome, Registration};
    use crate::app::{Binding, Event, Preferences};
    use crate::domain::account::{AccountKind, AccountSnapshot, Identity, Limits};

    #[test]
    fn only_a_matching_summary_can_survive_a_form_change() {
        let mut state = AppState::new(Some(Sample::Standard), false);
        let before = View::new(&state);
        state.update(Event::Command(Command::Open), &[]);
        let after = View::new(&state);
        assert!(before.changes_form(&after));
        assert!(after.changes_form(&before));

        let mut changed = after.clone();
        changed.usage = None;
        assert!(!before.changes_form(&changed));
        changed = after.clone();
        changed.limits[0].remaining = None;
        assert!(!before.changes_form(&changed));
        changed = after.clone();
        changed.page = Page::Account;
        assert!(!before.changes_form(&changed));
        changed = after;
        changed.service = Service::ApiKey;
        assert!(!before.changes_form(&changed));
    }

    #[test]
    fn sample_is_explicit_and_period_changes_only_usage() {
        let mut state = AppState::default();
        assert!(View::new(&state).limits.is_empty());
        state.sample = Some(Sample::Partial);
        let today = View::new(&state);

        state.update(Event::Command(Command::Select(Period::SevenDays)), &[]);
        let week = View::new(&state);

        assert!(week.limits == today.limits);
        assert!(week.description().contains("Partial"));
        assert_eq!(today.usage.unwrap().cost, "≈ $9.15");
        assert_eq!(week.usage.unwrap().tokens, "6.83M");
    }

    #[test]
    fn only_a_confirmed_key_session_uses_the_api_key_label() {
        for (kind, expected) in [
            (AccountKind::ApiKey, Service::ApiKey),
            (AccountKind::ChatGpt, Service::ChatGpt),
            (AccountKind::Unsupported, Service::WinPrompt),
            (AccountKind::SignedOut, Service::WinPrompt),
        ] {
            let mut state = AppState::default();
            let prefs = Preferences {
                account: Some(Binding {
                    home: [1; 32],
                    cli: [2; 32],
                }),
                ..Default::default()
            };
            state.update(Event::Accepted(Operation::Read), &[]);
            state.update(
                Event::Completed(Outcome::Read(Ok(prefs), Registration::Absent)),
                &[],
            );
            let request = state.connection.account.due(state.clock.now).unwrap();
            state.update(Event::Started(request), &[]);
            assert_eq!(View::new(&state).service, Service::WinPrompt);
            let snapshot = AccountSnapshot {
                kind,
                identity: Identity::default(),
                plan: Some("Synthetic".into()),
                limits: Ok(Limits::default()),
                activity: None,
            };

            state.update(Event::Observed(request, Ok(snapshot).into()), &[]);
            state.update(Event::Command(Command::Account), &[]);
            let view = View::new(&state);

            assert_eq!(view.service, expected);
            assert!(view.description().contains(expected.label()));
            assert_eq!(view.plan.is_some(), expected == Service::ChatGpt);
            assert_eq!(
                view.details.iter().any(|row| matches!(row,
                    Block::Pair(name, value) if name == "Service" && value == "API key"
                )),
                expected == Service::ApiKey
            );

            state.update(Event::Command(Command::Disconnect), &[]);
            assert_eq!(View::new(&state).service, Service::WinPrompt);
        }
    }
}

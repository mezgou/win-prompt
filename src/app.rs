#![forbid(unsafe_code)]

pub(crate) mod connection;
pub(crate) mod history;
pub(crate) mod preferences;
pub(crate) mod presentation;
pub(crate) mod schedule;
pub(crate) mod view;

use presentation::{Anchor, Desktop, Form, Presentation, presentation};

use crate::domain::account::{AccountRead, Action};
use crate::domain::period::Period;
use crate::domain::usage::HistoryError;
use connection::{Clock, Connection};
use history::{History, Observation, Ticket};
use preferences::{Operation, Outcome, Persistence, StartupAction};
use schedule::Request;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Binding {
    pub(crate) home: [u8; 32],
    pub(crate) cli: [u8; 32],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum EffectMode {
    #[default]
    System,
    On,
    Off,
}

impl EffectMode {
    pub(crate) fn from_override(enabled: Option<bool>) -> Self {
        match enabled {
            None => Self::System,
            Some(true) => Self::On,
            Some(false) => Self::Off,
        }
    }

    pub(crate) fn as_override(self) -> Option<bool> {
        match self {
            Self::System => None,
            Self::On => Some(true),
            Self::Off => Some(false),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum WidgetScale {
    Percent80 = 80,
    Percent90 = 90,
    #[default]
    Percent100 = 100,
    Percent110 = 110,
    Percent120 = 120,
}

impl WidgetScale {
    pub(crate) const ALL: [Self; 5] = [
        Self::Percent80,
        Self::Percent90,
        Self::Percent100,
        Self::Percent110,
        Self::Percent120,
    ];

    pub(crate) fn factor(self) -> f32 {
        f32::from(self as u8) / 100.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preferences {
    pub(crate) tray_only: bool,
    pub(crate) quiet: bool,
    pub(crate) compact_api: bool,
    pub(crate) animations: EffectMode,
    pub(crate) transparency: EffectMode,
    pub(crate) widget_scale: WidgetScale,
    pub(crate) locked: bool,
    pub(crate) anchor: Anchor,
    pub(crate) period: Period,
    pub(crate) startup: bool,
    pub(crate) account: Option<Binding>,
    pub(crate) history: Option<[u8; 32]>,
    pub(crate) history_paused: bool,
    pub(crate) pending_cleanup: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Open,
    Account,
    Connect,
    Grant,
    Disconnect,
    SignIn,
    CancelSignIn,
    Refresh,
    Activity,
    EnableHistory,
    GrantHistory,
    DisableHistory,
    ConfirmRemoval,
    RetryCleanup,
    Bucket(usize),
    BucketPage(usize),
    ActivityPage(usize),
    Collapse,
    Back,
    Select(Period),
    Tokens,
    Cost,
    TokenSection,
    PriceSection,
    Hybrid,
    TrayOnly,
    Quiet,
    CompactApi,
    Animations(EffectMode),
    Transparency(EffectMode),
    Scale(WidgetScale),
    Lock,
    Reset,
    Startup(StartupAction),
    RetryStartup(StartupAction),
    RetryPreferences,
    RecoverPreferences,
    ReloadPreferences,
    ConfirmReload,
    Exit,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Page {
    #[default]
    Summary,
    Account,
    Consent,
    Activity,
    Usage,
    HistoryConsent,
    HistoryRemoval,
}

pub(crate) enum Event {
    Tick,
    ClockChanged,
    DrawingFailed(bool),
    UsageObserved(Observation),
    HistoryFailed(Ticket, HistoryError),
    IndexStatus(Result<bool, HistoryError>),
    Started(Request),
    Observed(Request, AccountRead),
    Accepted(Operation),
    Completed(Outcome),
    DismissReload,
    Desktop {
        observation: Desktop,
        external_change: bool,
    },
    Command(Command),
    Hold(bool),
    Moved(Anchor),
    Escape,
    Tab(bool),
    Arrow(bool),
    Focus(Command),
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) enum Effect {
    #[default]
    None,
    Activate,
    Exit,
}

#[derive(Default)]
pub(crate) struct AppState {
    pub(crate) prefs: Preferences,
    pub(crate) persistence: Persistence,
    pub(crate) connection: Connection,
    pub(crate) history: History,
    pub(crate) clock: Clock,
    pub(crate) desktop: Desktop,
    pub(crate) exiting: bool,
    pub(crate) drawing_failed: bool,
    visit: bool,
    held: Option<Presentation>,
    collapsed: bool,
    pub(crate) page: Page,
    pub(crate) focus: Option<Command>,
    opener: Option<Command>,
    pub(crate) sample: Option<view::Sample>,
}

impl AppState {
    pub(crate) fn new(sample: Option<view::Sample>, hidden: bool) -> Self {
        Self {
            sample,
            prefs: Preferences {
                tray_only: hidden,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    pub(crate) fn presentation(&self) -> Presentation {
        presentation(self)
    }

    pub(crate) fn widget_visible(&self) -> bool {
        !self.drawing_failed && self.presentation().form != Form::Hidden
    }

    fn end_visit(&mut self) {
        self.persistence.dismiss_review();
        self.connection.dismiss();
        self.visit = false;
        self.page = Page::Summary;
        self.focus = None;
        self.opener = None;
    }

    fn open(&mut self, command: Command) -> Effect {
        if self.desktop.suppressed() {
            return Effect::None;
        }

        self.persistence.dismiss_review();
        self.visit = true;
        self.collapsed = false;
        // A nested history prompt returns to Usage first. Keep the summary
        // button that opened it, even when the folder inspection is retried.
        if !matches!(command, Command::EnableHistory | Command::DisableHistory)
            || !self.history.from_details
        {
            self.opener = Some(command);
        }

        self.page = match command {
            Command::Account => Page::Account,
            Command::Connect => Page::Consent,
            Command::Activity => Page::Activity,
            Command::EnableHistory => Page::HistoryConsent,
            Command::DisableHistory => Page::HistoryRemoval,
            Command::Tokens | Command::Cost => Page::Usage,
            _ => Page::Summary,
        };
        self.focus = Some(match command {
            Command::Tokens => Command::TokenSection,
            Command::Cost => Command::PriceSection,
            _ if self.page == Page::Summary => Command::Account,
            _ => Command::Back,
        });
        Effect::Activate
    }

    #[cfg(test)]
    pub(crate) fn update(&mut self, event: Event, tabs: &[Command]) -> Effect {
        self.update_at(event, tabs, self.clock.clone())
    }

    pub(crate) fn update_at(&mut self, event: Event, tabs: &[Command], clock: Clock) -> Effect {
        // A terminal source reply can arrive after the settings mailbox closes.
        // Only finish the persistence work requested before Exit.
        if self.exiting && !matches!(event, Event::Accepted(_) | Event::Completed(_)) {
            return Effect::None;
        }

        self.clock = clock;
        let effect = self.apply(event, tabs);
        self.synchronize_account();
        self.synchronize_history();
        effect
    }

    fn apply(&mut self, event: Event, tabs: &[Command]) -> Effect {
        use Command::*;

        if matches!(event, Event::Escape | Event::Command(Back)) {
            self.persistence.dismiss_review();
        }

        match event {
            Event::Command(command)
                if (self.desktop.locked || self.desktop.suspended)
                    && !matches!(command, Exit | CancelSignIn | Collapse) =>
            {
                return Effect::None;
            }
            Event::DrawingFailed(failed) => self.drawing_failed = failed,
            Event::ClockChanged => self.history.clock_changed(),
            Event::UsageObserved(observed) => self.usage_observed(observed),
            Event::HistoryFailed(ticket, error) => self.history_problem(ticket, error),
            Event::IndexStatus(status) => self.index_status(status),
            Event::Command(EnableHistory) if self.may_enable_history() => {
                self.history.inspect(self.page);
                return self.open(EnableHistory);
            }
            Event::Command(GrantHistory)
                if self.page == Page::HistoryConsent && self.may_enable_history() =>
            {
                self.grant_history()
            }
            Event::Command(DisableHistory) if self.may_clear_history() => {
                self.history.from_details = self.page == Page::Usage;
                return self.open(DisableHistory);
            }
            Event::Command(ConfirmRemoval)
                if self.page == Page::HistoryRemoval && self.may_clear_history() =>
            {
                self.clear_history()
            }
            Event::Command(RetryCleanup) if self.prefs.pending_cleanup => {
                self.history.cleanup_failed = false;
                self.persistence.retry();
            }
            Event::Started(request) => self.connection.account.started(request, self.clock.now),
            Event::Observed(request, result) => self.observed(request, result),
            Event::Command(Connect) if self.may_connect() => {
                self.connection.inspect(self.page);
                return self.open(Connect);
            }
            Event::Command(Grant) if self.page == Page::Consent && self.may_connect() => {
                self.grant()
            }
            Event::Command(Disconnect) => self.disconnect(),
            Event::Command(SignIn) => self
                .connection
                .account
                .manual(Action::SignIn, self.clock.now),
            Event::Command(CancelSignIn) if self.connection.signing_in() => {
                self.connection.account.cancel()
            }
            Event::Command(Refresh) => {
                self.connection
                    .account
                    .manual(Action::Refresh, self.clock.now);
                self.history.refresh();
            }
            Event::Command(Activity) if self.connection.chatgpt() => {
                self.connection.activity_page = 0;
                self.connection
                    .account
                    .manual(Action::Activity, self.clock.now);
                return self.open(Activity);
            }
            Event::Command(Bucket(index)) => self.connection.select(index),
            Event::Command(BucketPage(page)) => self.browse_limits(page),
            Event::Command(ActivityPage(page)) => self.browse_activity(page),
            Event::Accepted(operation) => self.persistence.accepted(operation),
            Event::Completed(outcome) => {
                if let Err(problem) = self.persistence.result(
                    outcome,
                    &mut self.prefs,
                    &mut self.connection,
                    &mut self.history,
                ) {
                    self.stop_sources(problem);
                }
            }
            Event::Command(command @ (Startup(_) | RetryStartup(_))) => {
                self.persistence.request_startup(command)
            }
            Event::Command(RetryPreferences) => self.persistence.retry(),
            Event::Command(RecoverPreferences) => self.persistence.recover(&mut self.prefs),
            Event::Command(ReloadPreferences) if !self.desktop.suppressed() => {
                self.persistence.review()
            }
            Event::Command(ConfirmReload) if !self.desktop.suppressed() => {
                self.persistence.confirm_reload()
            }
            Event::DismissReload => self.persistence.dismiss_review(),
            Event::Desktop {
                observation,
                external_change,
            } => {
                self.desktop = observation;
                if external_change {
                    self.persistence.dismiss_review();
                }
                if observation.suppressed() {
                    self.held = None;
                    self.end_visit();
                }
                if external_change {
                    self.collapsed = false;
                    if self.held.is_none() {
                        self.end_visit();
                    }
                }
            }
            Event::Hold(hold) => self.held = hold.then(|| self.presentation()),
            Event::Focus(command)
                if tab_position(tabs, command).is_some()
                    && self.presentation().form != Form::Hidden =>
            {
                let effect = if self.visit {
                    Effect::None
                } else {
                    self.open(Open)
                };
                if command != Open {
                    self.focus = Some(command);
                }
                return effect;
            }
            Event::Moved(anchor) if !self.prefs.locked => self.prefs.anchor = anchor,
            Event::Command(Exit) => {
                self.exiting = true;
                self.held = None;
                self.end_visit();
                return Effect::Exit;
            }
            Event::Command(command @ (Open | Account | Tokens | Cost)) => {
                return self.open(command);
            }
            Event::Command(Back) | Event::Escape
                if self.page == Page::Activity
                    || (self.page == Page::Consent && self.connection.from_account) =>
            {
                self.focus = Some(if self.page == Page::Activity {
                    Activity
                } else {
                    Connect
                });
                self.page = Page::Account;
                self.opener = Some(Account);
                self.connection.dismiss();
            }
            Event::Command(Back) | Event::Escape
                if matches!(self.page, Page::HistoryConsent | Page::HistoryRemoval)
                    && self.history.from_details =>
            {
                self.focus = Some(if self.page == Page::HistoryRemoval {
                    DisableHistory
                } else {
                    EnableHistory
                });
                self.page = Page::Usage;
            }
            Event::Command(Back) | Event::Escape if self.page != Page::Summary => {
                self.connection.dismiss();
                self.page = Page::Summary;
                self.focus = self.opener.take();
            }
            Event::Command(Collapse) | Event::Escape => {
                self.end_visit();
                self.collapsed = self.desktop.desktop;
            }
            Event::Command(Select(period)) => {
                self.prefs.period = period;
                if self.visit {
                    self.focus = Some(Select(period));
                }
            }
            Event::Command(command @ (Hybrid | TrayOnly | Quiet)) => {
                self.end_visit();
                self.collapsed = false;
                if command == Quiet {
                    self.prefs.quiet = !self.prefs.quiet;
                } else {
                    self.prefs.tray_only = command == TrayOnly;
                }
            }
            Event::Command(CompactApi) => self.prefs.compact_api = !self.prefs.compact_api,
            Event::Command(Animations(mode)) => self.prefs.animations = mode,
            Event::Command(Transparency(mode)) => self.prefs.transparency = mode,
            Event::Command(Scale(scale)) => self.prefs.widget_scale = scale,
            Event::Command(Lock) => self.prefs.locked = !self.prefs.locked,
            Event::Command(Reset) => self.prefs.anchor = Anchor::default(),
            Event::Tab(forward) if self.visit && !tabs.is_empty() => {
                let current = self.focus.and_then(|focus| tab_position(tabs, focus));
                let next = match current {
                    Some(i) => adjacent(i, tabs.len(), forward),
                    None if forward => 0,
                    None => tabs.len() - 1,
                };
                self.focus = Some(tabs[next]);
            }
            Event::Arrow(forward) if self.visit => {
                if let Some(Select(period)) = self.focus {
                    let i = adjacent(period.index(), Period::ALL.len(), forward);
                    self.prefs.period = Period::ALL[i];
                    self.focus = Some(Select(self.prefs.period));
                } else if let Some(Bucket(i)) = self.focus
                    && let Some(limits) = self.connection.limits()
                    && i < limits.buckets.len()
                {
                    let next = adjacent(i, limits.buckets.len(), forward);
                    self.connection.select(next);
                    self.focus = Some(Bucket(next));
                }
            }
            _ => {}
        }

        if self.presentation().form == Form::Hidden {
            self.focus = None;
        }
        Effect::None
    }
}

/// UI Automation can focus an unselected radio. Its group still has one tab stop.
fn tab_position(tabs: &[Command], target: Command) -> Option<usize> {
    use Command::{Bucket, Select};

    tabs.iter().position(|&tab| {
        tab == target
            || matches!(
                (tab, target),
                (Select(_), Select(_)) | (Bucket(_), Bucket(_))
            )
    })
}

fn adjacent(i: usize, len: usize, forward: bool) -> usize {
    if forward {
        (i + 1) % len
    } else {
        (i + len - 1) % len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Command::*;

    impl AppState {
        fn command(&mut self, action: Command) -> Effect {
            self.update(Event::Command(action), &[])
        }

        fn observe(&mut self, desktop: bool, fullscreen: bool) {
            let observation = Desktop {
                desktop,
                fullscreen,
                ..Default::default()
            };
            self.update(
                Event::Desktop {
                    observation,
                    external_change: true,
                },
                &[],
            );
        }
    }

    #[test]
    fn temporary_visits_do_not_override_suppression_or_visibility_choices() {
        let mut state = AppState::default();
        assert_eq!(state.presentation().form, Form::Compact);
        state.observe(true, false);
        assert_eq!(state.presentation().form, Form::Expanded);
        assert!(!state.presentation().topmost);
        assert!(!state.presentation().interactive);

        state.command(Collapse);
        assert_eq!(state.presentation().form, Form::Compact);
        state.command(TrayOnly);
        assert_eq!(state.presentation().form, Form::Hidden);
        assert_eq!(state.command(Open), Effect::Activate);
        assert!(state.presentation().interactive);

        state.update(Event::Hold(true), &[]);
        state.observe(false, true);
        assert_eq!(state.command(Open), Effect::None);
        assert_eq!(state.presentation().form, Form::Hidden);

        state.observe(false, false);
        assert_eq!(state.presentation().form, Form::Hidden);
        state.command(Hybrid);
        state.command(Quiet);
        state.command(Open);
        state.update(Event::Escape, &[]);
        assert_eq!(state.presentation().form, Form::Hidden);
    }

    #[test]
    fn automation_can_focus_an_unselected_radio_without_changing_the_selection() {
        let mut state = AppState::new(Some(view::Sample::Standard), false);
        state.observe(true, false);
        let tabs = [Account, Collapse, Select(Period::Today), Tokens, Cost];

        let target = Select(Period::SevenDays);
        let effect = state.update(Event::Focus(target), &tabs);

        assert_eq!(effect, Effect::Activate);
        assert_eq!(state.focus, Some(target));
        assert_eq!(state.prefs.period, Period::Today);
        state.update(Event::Tab(true), &tabs);
        assert_eq!(state.focus, Some(Tokens));
        state.update(Event::Focus(target), &tabs);
        state.update(Event::Tab(false), &tabs);
        assert_eq!(state.focus, Some(Collapse));
        assert_eq!(state.prefs.period, Period::Today);
    }

    #[test]
    fn drag_preserves_form_and_reset_preserves_lock() {
        let mut state = AppState::default();
        state.update(Event::Hold(true), &[]);
        state.observe(true, false);
        assert_eq!(state.presentation().form, Form::Compact);

        state.update(Event::Hold(false), &[]);
        assert_eq!(state.presentation().form, Form::Expanded);

        state.command(Lock);
        state.command(Reset);
        state.update(
            Event::Moved(Anchor {
                x: 95,
                ..Default::default()
            }),
            &[],
        );
        assert_eq!(state.prefs.anchor, Anchor::default());
        assert!(state.prefs.locked);
    }

    #[test]
    fn escape_returns_to_opener_and_arrows_wrap_periods() {
        let mut state = AppState::default();
        state.command(Cost);

        state.update(Event::Escape, &[]);
        assert_eq!(state.page, Page::Summary);
        assert_eq!(state.focus, Some(Cost));

        state.update(Event::Tab(true), &[Select(Period::Today), Cost]);
        state.update(Event::Arrow(false), &[]);
        assert_eq!(state.prefs.period, Period::ThisMonth);

        state.observe(false, false);
        assert_eq!(state.focus, None);
        assert!(!state.presentation().interactive);
    }
}

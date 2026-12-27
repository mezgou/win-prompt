#![forbid(unsafe_code)]

pub(crate) mod preferences;
pub(crate) mod presentation;
pub(crate) mod view;

use presentation::{Anchor, Desktop, Form, Presentation, presentation};

use crate::domain::period::Period;
use preferences::{Operation, Outcome, Persistence};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Binding {
    pub(crate) home: [u8; 32],
    pub(crate) cli: [u8; 32],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preferences {
    pub(crate) tray_only: bool,
    pub(crate) quiet: bool,
    pub(crate) locked: bool,
    pub(crate) anchor: Anchor,
    pub(crate) period: Period,
    pub(crate) startup: bool,
    pub(crate) account: Option<Binding>,
    pub(crate) history: Option<[u8; 32]>,
    pub(crate) pending_cleanup: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Open,
    Account,
    Collapse,
    Back,
    Select(Period),
    Tokens,
    Cost,
    Hybrid,
    TrayOnly,
    Quiet,
    Lock,
    Reset,
    Startup,
    RetryPreferences,
    RecoverPreferences,
    Exit,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Page {
    #[default]
    Summary,
    Account,
    Usage,
}

pub(crate) enum Event {
    Accepted(Operation),
    Completed(Outcome),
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
    pub(crate) desktop: Desktop,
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

    fn end_visit(&mut self) {
        self.visit = false;
        self.page = Page::Summary;
        self.focus = None;
        self.opener = None;
    }

    fn open(&mut self, command: Command) -> Effect {
        if self.desktop.suppressed() {
            return Effect::None;
        }

        self.visit = true;
        self.collapsed = false;
        self.opener = Some(command);
        self.page = match command {
            Command::Account => Page::Account,
            Command::Tokens | Command::Cost => Page::Usage,
            _ => Page::Summary,
        };
        self.focus = Some(if self.page == Page::Summary {
            Command::Account
        } else {
            Command::Back
        });
        Effect::Activate
    }

    pub(crate) fn update(&mut self, event: Event, tabs: &[Command]) -> Effect {
        use Command::*;

        match event {
            Event::Accepted(operation) => self.persistence.accepted(operation),
            Event::Completed(outcome) => self.persistence.result(outcome, &mut self.prefs),
            Event::Command(Startup) => self.persistence.toggle_startup(),
            Event::Command(RetryPreferences) => self.persistence.retry(),
            Event::Command(RecoverPreferences) => self.persistence.recover(&mut self.prefs),
            Event::Desktop {
                observation,
                external_change,
            } => {
                self.desktop = observation;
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
            Event::Focus(command) if self.visit => self.focus = Some(command),
            Event::Moved(anchor) if !self.prefs.locked => self.prefs.anchor = anchor,
            Event::Command(Exit) => return Effect::Exit,
            Event::Command(command @ (Open | Account | Tokens | Cost)) => {
                return self.open(command);
            }
            Event::Command(Back) | Event::Escape if self.page != Page::Summary => {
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
            Event::Command(Lock) => self.prefs.locked = !self.prefs.locked,
            Event::Command(Reset) => self.prefs.anchor = Anchor::default(),
            Event::Tab(forward) if self.visit && !tabs.is_empty() => {
                let current = tabs.iter().position(|&item| self.focus == Some(item));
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

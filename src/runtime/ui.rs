mod automation;
mod recovery;

use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use windows::Win32::Foundation::{E_FAIL, POINT, RECT};
use windows::core::Result;

use super::workers::Workers;
use crate::app::connection::Clock;
use crate::app::preferences::{Outcome, Problem, ReadError, Registration, StartupAction};
use crate::app::presentation::{Form, pixel_size};
use crate::app::schedule::Now;
use crate::app::view::{Sample, View};
use crate::app::{AppState, Command, Effect, EffectMode, Event, WidgetScale};
use crate::domain::account::Failure;
use crate::platform::Display;
use crate::platform::desktop::DesktopObserver;
use crate::platform::local::Directory;
use crate::platform::placement::{ClickArea, Drag, Monitor};
use crate::platform::session::Session;
use crate::platform::shell::{MenuItem, Tray};
use crate::platform::window::{self, DESKTOP, Host, Key, Pointer};
use crate::render::{Frame, Layout, Motion, Renderer, Text};

// Do not light up the Collapse button or count a release on it as a click
// when the press actually started on a read-only part of the summary.
#[derive(Clone, Copy)]
enum Press {
    Button(Command),
    Background(ClickArea),
}

// Drop order is ownership order. Release hooks, graphics and tray before HWNDs.
pub(super) struct Ui {
    observer: DesktopObserver,
    renderer: Renderer,
    tray: Tray,
    host: Host,
    session: Session,
    state: AppState,
    start: Instant,
    zone: TimeZone,
    monitor: Monitor,
    frame_interval: Duration,
    display: Display,
    bounds: RECT,
    layout: Layout,
    motion: Motion,
    text: Option<Text>,
    view: Option<View>,
    refresh_view: bool,
    next_label: Option<i64>,
    drag: Option<Drag>,
    hover: Option<Command>,
    pressed: Option<Press>,
    keyboard_cues: bool,
    paint: bool,
    scrolled: bool,
    available: (f32, f32),
    activate: bool,
    retry_render: bool,
    recovery: recovery::Recovery,
    #[cfg(test)]
    submitted_focus: Option<Command>,
    #[cfg(test)]
    frame_probe: Option<first_frame::Probe>,
}

impl Ui {
    pub(super) fn new(sample: Option<Sample>, hidden: bool) -> Result<Self> {
        let host = Host::new()?;
        let mut tray = Tray::new(host.hwnd())?;
        tray.add();

        let observer = DesktopObserver::new(host.hwnd(), DESKTOP)?;
        let state = AppState::new(sample, hidden);
        let monitor = Monitor::resolve(&state.prefs.anchor).ok_or(E_FAIL)?;
        Ok(Self {
            observer,
            renderer: Renderer::new(window::MATERIAL),
            tray,
            host,
            session: Session::read(),
            state,
            start: Instant::now(),
            zone: system_zone(),
            frame_interval: monitor.frame_interval(),
            monitor,
            display: Display::read(),
            bounds: RECT::default(),
            layout: Layout::default(),
            motion: Motion::default(),
            text: None,
            view: None,
            refresh_view: true,
            next_label: None,
            drag: None,
            hover: None,
            pressed: None,
            keyboard_cues: false,
            paint: true,
            scrolled: false,
            available: (0.0, 0.0),
            activate: false,
            retry_render: false,
            recovery: recovery::Recovery::default(),
            #[cfg(test)]
            submitted_focus: None,
            #[cfg(test)]
            frame_probe: None,
        })
    }

    pub(super) fn run(
        &mut self,
        directory: Option<Directory>,
    ) -> std::result::Result<(), &'static str> {
        let mut workers = directory
            .map(Workers::start)
            .transpose()
            .map_err(|_| "Could not start the local worker.")?;
        #[cfg(test)]
        if let Some(probe) = &mut self.frame_probe {
            assert!(workers.is_none());
            workers = probe.worker.take();
        }
        self.resample();
        loop {
            if let Some(workers) = &mut workers {
                self.service(workers);
                if self.state.exiting {
                    if self.state.settled() && workers.shutdown() {
                        return Ok(());
                    }
                    self.host.next(Some(workers.signal()), None, None)?;
                    continue;
                }
            }
            if !self.tray.registered
                && !self.state.desktop.suppressed()
                && !self.settings_busy()
                && (self.state.drawing_failed || self.state.presentation().form == Form::Hidden)
            {
                self.dispatch(Event::Command(Command::Open));
            }
            if self.present().is_err() {
                self.drawing_error();
                if !self.tray.registered {
                    return Err("Both the widget and the notification area are unavailable.");
                }
                // Service cancellation of a background read before the next wait.
                continue;
            }
            self.review_consent();

            let event = self.host.next(
                workers.as_ref().map(Workers::signal),
                workers.as_ref().and_then(|workers| self.deadline(workers)),
                self.motion.delay(self.start.elapsed()),
            )?;
            if self.handle(event) == Effect::Exit {
                self.dismiss_review();
                self.host.hide();
                if workers.is_none() {
                    return Ok(());
                }
            }
        }
    }

    fn service(&mut self, workers: &mut Workers) {
        let mut reviewed = false;
        for event in workers.drain() {
            if matches!(event, Event::Completed(Outcome::Changed | Outcome::Failed)) {
                self.cancel();
                self.dismiss_review();
                self.hover = None;
                self.activate = false;
            }
            reviewed |= matches!(event, Event::Completed(Outcome::Reviewed(Ok(_))));
            let loading = self.state.persistence.loading();
            self.dispatch(event);
            if loading && !self.state.persistence.loading() && !self.state.exiting {
                self.resolve_monitor();
                self.resample();
            }
        }

        if reviewed && self.state.persistence.reviewed().is_some() {
            // Foreground or session notifications can still be queued behind
            // the file reply. Do not raise a question over another application.
            self.resample();
            self.request_confirmation(Command::ConfirmReload);
        }

        if !self.state.exiting {
            self.dispatch(Event::Tick);
        }

        #[cfg(test)]
        super::response::observe(&mut self.state, self.tray.registered);
        #[cfg(test)]
        if let Some(probe) = &self.frame_probe {
            probe.progress(&self.state);
        }

        workers.history(self.state.history.plan());
        if let Some(pending) = self.state.pending()
            && let Some(event) = workers.submit(pending)
        {
            self.dispatch(event);
        }

        if self.state.exiting {
            workers.cancel_unless(None);
            return;
        }

        let account = &self.state.connection.account;
        workers.cancel_unless(account.active());
        if workers.idle()
            && let Some(binding) = self.state.connection.bound
            && let Some(request) = account.due(self.state.clock.now)
        {
            let clock = self.state.clock.clone();
            let started = workers.begin(request, binding);
            self.dispatch_at(Event::Started(request), clock);
            if !started {
                self.dispatch(Event::Observed(request, Err(Failure::Transport).into()));
            }
        }
    }

    fn deadline(&self, workers: &Workers) -> Option<Duration> {
        let next = if workers.idle() {
            self.state.connection.account.next(self.state.clock.now)
        } else {
            None
        };
        let delay = next
            .into_iter()
            .chain(self.state.label_tick())
            .chain(self.state.history_deadline())
            .min()?;
        Some(
            delay.saturating_sub(
                self.start
                    .elapsed()
                    .saturating_sub(self.state.clock.now.elapsed),
            ),
        )
    }

    fn dispatch(&mut self, event: Event) -> Effect {
        let clock = Clock {
            now: Now {
                unix: Timestamp::now().as_second(),
                elapsed: self.start.elapsed(),
            },
            zone: self.zone.clone(),
        };
        self.dispatch_at(event, clock)
    }

    fn dispatch_at(&mut self, event: Event, clock: Clock) -> Effect {
        let open = matches!(event, Event::Command(Command::Open));
        let before = self.state.page;
        let animations = self.state.prefs.animations;
        let transparency = self.state.prefs.transparency;
        let widget_scale = self.state.prefs.widget_scale;
        let compact_api = self.state.prefs.compact_api;
        let owner = self.state.connection.account.generation();
        let had_usage = self.state.history.latest.is_some();
        let previous = self.state.persistence.warning();
        let forget = matches!(
            event,
            Event::Command(Command::Disconnect)
                | Event::Completed(Outcome::Changed | Outcome::Failed)
        );
        self.refresh_view |= !matches!(event, Event::Tick | Event::Accepted(_) | Event::Moved(_));
        self.refresh_view |= clock.now.unix < self.state.clock.now.unix
            || self.next_label.is_some_and(|at| clock.now.unix >= at);
        let effect = self.state.update_at(event, &self.layout.tabs, clock);
        if widget_scale != self.state.prefs.widget_scale
            || compact_api != self.state.prefs.compact_api
        {
            // A reload can also change the form. Never interpolate geometry
            // measured with different settings or leave a failed layout hidden.
            self.motion = Motion::default();
            self.available = (0.0, 0.0);
            self.retry();
        }
        if animations != self.state.prefs.animations {
            self.apply_motion_policy();
        }
        // The material can change without altering a single layout element.
        if transparency != self.state.prefs.transparency {
            self.retry();
        }
        if self.state.focus.is_none() {
            self.keyboard_cues = false;
        }
        if had_usage != self.state.history.latest.is_some() {
            self.refresh_view = true;
        }
        if forget
            || owner != self.state.connection.account.generation()
            || before != self.state.page
            || (had_usage && self.state.history.latest.is_none())
        {
            self.finish_motion();
            if let Some(text) = &mut self.text {
                text.clear();
            }
        }
        if self.state.persistence.warning() != previous {
            self.status_tip();
        }
        if effect == Effect::Activate && (open || !self.state.drawing_failed) {
            self.dismiss_review();
            self.activate = true;
            self.retry();
        }
        effect
    }

    fn status_tip(&mut self) {
        if let Some(warning) = self.state.persistence.warning() {
            self.tray.update(warning);
        } else if self.state.history.cleanup_failed {
            self.tray
                .update("WinPrompt · Cleanup incomplete. Choose Retry cleanup.");
        } else if self.state.drawing_failed {
            self.tray.update(recovery::tip(&self.state));
        } else if self.state.desktop.suppressed() || self.settings_busy() || self.state.exiting {
            self.tray.update("WinPrompt");
        } else if let Some(view) = &self.view {
            self.tray.update(&view.tray_summary());
        } else if self.state.prefs.tray_only && !self.state.prefs.quiet {
            self.tray.update(&View::new(&self.state).tray_summary());
        } else {
            self.tray.update("WinPrompt");
        }
    }

    fn retry(&mut self) {
        self.renderer.retry();
        self.retry_render = self.state.drawing_failed;
        self.paint = true;
    }

    fn finish_motion(&mut self) {
        if self.motion.moving() {
            self.motion = Motion::default();
            self.paint = true;
            self.scrolled = true;
        }
    }

    fn animation_interval(&self) -> Option<Duration> {
        self.display
            .allows_motion(self.state.prefs.animations)
            .then_some(self.frame_interval)
    }

    fn apply_motion_policy(&mut self) {
        if self.animation_interval().is_none() {
            // A preference alone need not change the view. Retire every wake
            // and keep the final pointer fill even if motion resumes immediately.
            self.scrolled |= self.motion.moving();
            self.motion.sample(
                self.state.clock.now.elapsed,
                None,
                self.hover,
                self.pressed_button(),
            );
            self.paint = true;
        }
    }

    // Logical focus still drives keyboard navigation, scrolling and UI Automation.
    fn focus_cue(&self) -> Option<Command> {
        self.state.focus.filter(|_| {
            self.keyboard_cues || self.display.always_show_focus || self.display.contrast
        })
    }

    fn set_keyboard_cues(&mut self, visible: bool) {
        // A key or UIA SetFocus can reveal the already focused target.
        let previous = self.focus_cue();
        self.keyboard_cues = visible;
        self.paint |= previous != self.focus_cue();
    }

    fn handle(&mut self, event: window::Event) -> Effect {
        use window::Event as Input;

        #[cfg(test)]
        if let Some(probe) = &mut self.frame_probe
            && !probe.input(&event)
        {
            return Effect::None;
        }
        #[cfg(test)]
        if super::response::active() && matches!(event, Input::Menu(_) | Input::TrayOpen { .. }) {
            return Effect::None;
        }

        if (self.state.drawing_failed || self.settings_busy())
            && matches!(
                event,
                Input::Pointer(..)
                    | Input::Pan(_)
                    | Input::Wheel(_)
                    | Input::Automation(_)
                    | Input::Key(_)
            )
        {
            return Effect::None;
        }
        if self.motion.moving() {
            match event {
                // Outgoing targets are retired. Incoming bounds become
                // actionable together, after placement of the last frame.
                Input::Pointer(..) | Input::Pan(_) | Input::Wheel(_) | Input::Automation(_) => {
                    return Effect::None;
                }
                Input::Key(Key::Escape) => {}
                Input::Key(_) | Input::Menu(_) => self.finish_motion(),
                _ => {}
            }
        }

        match event {
            Input::Wake => {}
            Input::Review(id, accepted) => {
                self.resample();
                self.answer_review(id, accepted);
            }
            Input::TaskbarCreated => {
                self.tray.add();
                self.observer.explorer_restarted();
                self.resample();
            }
            Input::Display => self.display_changed(),
            Input::Desktop => self.resample(),
            Input::Repaint => self.paint = true,
            Input::Clock => {
                self.zone = system_zone();
                self.dispatch(Event::ClockChanged);
                self.resample();
            }
            Input::Session(change) => {
                self.session.change(change);
                if !self.session.blocked() {
                    self.zone = system_zone();
                }
                self.resample();
            }
            Input::Suspend(suspended) => {
                if !suspended {
                    self.zone = system_zone();
                }
                let mut next = self.state.desktop;
                next.suspended = suspended;
                self.observe(next);
            }
            Input::Menu(point) => return self.menu(point),
            Input::TrayOpen { keyboard } => {
                self.session.resolve_unknown();
                self.resample();
                self.set_keyboard_cues(keyboard);
                return self.dispatch(Event::Command(Command::Open));
            }
            Input::Exit => {
                self.resample();
                return self.dispatch(Event::Command(Command::Exit));
            }
            Input::Pointer(action, point) => self.pointer(action, point),
            Input::Wheel(delta) => self.pointer_scroll(-f32::from(delta) * 0.5),
            Input::Pan(pixels) => self.pointer_scroll(pixels as f32 / self.scale()),
            Input::Leave => self.hover(None),
            Input::Cancel => self.cancel(),
            Input::Key(Key::Escape) if self.drag.is_some() => self.cancel(),
            Input::Automation(action) => self.automation(action),
            Input::Key(key) => {
                self.set_keyboard_cues(true);
                let event = match key {
                    Key::Page(forward) | Key::Edge(forward) => {
                        let amount = if matches!(key, Key::Edge(_)) {
                            f32::MAX
                        } else {
                            self.layout
                                .viewport()
                                .map_or(0.0, |(_, height)| (height - 22.0).max(16.0))
                        };
                        self.scroll(if forward { amount } else { -amount });
                        return Effect::None;
                    }
                    Key::Arrow(forward)
                        if !matches!(
                            self.state.focus,
                            Some(Command::Select(_) | Command::Bucket(_))
                        ) =>
                    {
                        self.scroll(if forward { 32.0 } else { -32.0 });
                        return Effect::None;
                    }
                    Key::Tab(forward) => Event::Tab(forward),
                    Key::Arrow(forward) => Event::Arrow(forward),
                    Key::Escape => Event::Escape,
                    Key::Invoke => match visible_command(&self.layout, self.state.focus) {
                        Some(command) => Event::Command(command),
                        None => return Effect::None,
                    },
                };
                return self.dispatch(event);
            }
        }
        Effect::None
    }

    fn resample(&mut self) {
        let bounds = self.monitor.bounds;
        self.observe(self.state.desktop);
        // Fullscreen suppression can cancel a drag back to another monitor.
        // Recheck the restored location once, with capture already released.
        if self.monitor.bounds != bounds {
            self.observe(self.state.desktop);
        }
    }

    fn observe(&mut self, mut observation: crate::app::presentation::Desktop) {
        observation.locked = self.session.blocked();
        let current = self.observer.resample(self.monitor.bounds);
        observation.desktop = current.desktop;
        observation.fullscreen = current.fullscreen;
        observation.presenting = current.presenting;
        if observation.suppressed() {
            self.cancel();
            self.activate = false;
        }
        if current.external_change || observation.suppressed() {
            self.dismiss_review();
        }

        self.dispatch(Event::Desktop {
            observation,
            external_change: current.external_change,
        });
    }

    fn resolve_monitor(&mut self) {
        if let Some(monitor) = Monitor::resolve(&self.state.prefs.anchor) {
            self.frame_interval = monitor.frame_interval();
            self.monitor = monitor;
        }
    }

    fn display_changed(&mut self) {
        self.zone = system_zone();
        let mut monitor_changed = true;

        // Crossing a DPI boundary can itself trigger this notification. During
        // capture the saved monitor still belongs to the previous placement.
        if let Some(point) = self.drag.as_ref().and_then(|drag| drag.point) {
            let current = Monitor::at(point).filter(|m| m.same_device(&self.monitor));
            self.set_drag_monitor(current);
        } else if let Some(monitor) = Monitor::resolve(&self.state.prefs.anchor) {
            // A press on a relocated target is no longer a valid click.
            monitor_changed = self.monitor != monitor;
            if monitor_changed && (self.drag.is_some() || self.pressed.is_some()) {
                self.cancel();
            }
            self.monitor = monitor;
        } else {
            self.cancel();
        }
        self.frame_interval = self.monitor.frame_interval();
        self.update_display(Display::read(), monitor_changed);
        self.resample();
    }

    fn update_display(&mut self, display: Display, monitor_changed: bool) {
        // A Windows animation notification alone must not interrupt an opt-in
        // transition. Only invalidate geometry when its inputs change.
        if monitor_changed
            || self.display.text != display.text
            || self.display.contrast != display.contrast
        {
            self.motion = Motion::default();
            self.available = (0.0, 0.0);
        }
        self.display = display;
        self.apply_motion_policy();
        self.refresh_view = true;
        self.retry();
    }

    fn items(state: &AppState) -> Vec<MenuItem> {
        use Command::*;
        use MenuItem::{Action, Separator, Submenu};

        let prefs = &state.prefs;
        let mut items = vec![Action((Open, "Open WinPrompt", false))];
        if state.sample.is_none() && state.persistence.loading() {
            items.push(Action((Exit, "Exit WinPrompt", false)));
            return items;
        }
        let connection = &state.connection;
        if prefs.account.is_some() || prefs.history.is_some() {
            items.push(Action((Refresh, "Refresh", false)));
        }
        if prefs.account.is_some() {
            items.push(Separator);
            if connection.signing_in() {
                items.push(Action((CancelSignIn, "Cancel sign-in", false)));
            } else if connection.signed_out() {
                items.push(Action((SignIn, "Sign in with ChatGPT…", false)));
            }
            items.push(Action((Disconnect, "Disconnect from Codex", false)));
        } else if state.may_connect() {
            items.push(Separator);
            items.push(Action((Connect, "Connect to Codex…", false)));
        }
        if state.may_enable_history() {
            items.push(Separator);
            let title = if state.prefs.history_paused {
                "Confirm history folder…"
            } else if prefs.history.is_some() {
                "Rebuild local index…"
            } else {
                "Enable local history…"
            };
            items.push(Action((EnableHistory, title, false)));
        }
        if state.may_clear_history() {
            if items
                .last()
                .is_none_or(|last| !matches!(last, Action((EnableHistory, _, _))))
            {
                items.push(Separator);
            }
            items.push(Action((
                DisableHistory,
                if prefs.history.is_some() {
                    "Disable and clear local history…"
                } else {
                    "Clear saved history data…"
                },
                false,
            )));
        } else if state.history.cleanup_failed {
            items.push(Separator);
            items.push(Action((RetryCleanup, "Retry cleanup", false)));
        }
        if let Some(problem) = state.persistence.problem {
            match problem {
                Problem::Read(ReadError::Invalid | ReadError::Newer) => items.push(Action((
                    RecoverPreferences,
                    "Reset unreadable settings…",
                    false,
                ))),
                Problem::Changed | Problem::Read(ReadError::Unreadable) => {
                    items.push(Action((ReloadPreferences, "Reload settings…", false)))
                }
                Problem::Write => {
                    items.push(Action((RetryPreferences, "Retry saving settings", false)))
                }
                Problem::Worker => {}
            }
        }
        if state.persistence.can_recheck_startup() {
            items.push(Action((
                Startup(StartupAction::Check),
                "Recheck startup",
                false,
            )));
        }
        let effect_menu = |name, selected, command: fn(EffectMode) -> Command| {
            let choices = [
                (EffectMode::System, "&System"),
                (EffectMode::On, "&On"),
                (EffectMode::Off, "O&ff"),
            ];
            let actions = choices.map(|(mode, label)| (command(mode), label, selected == mode));
            Submenu(name, actions.into())
        };
        items.extend([
            Separator,
            Action((Hybrid, "Hybrid", !prefs.tray_only)),
            Action((TrayOnly, "Tray only", prefs.tray_only)),
            Action((Quiet, "Quiet mode", prefs.quiet)),
            Action((CompactApi, "Show API in Compact", prefs.compact_api)),
            effect_menu("&Animations", prefs.animations, Animations),
            effect_menu("&Transparency", prefs.transparency, Transparency),
            Submenu(
                "&Widget scale",
                WidgetScale::ALL
                    .into_iter()
                    .zip(["&80%", "&90%", "10&0%", "1&10%", "1&20%"])
                    .map(|(scale, label)| (Scale(scale), label, prefs.widget_scale == scale))
                    .collect(),
            ),
            Separator,
            Action((Lock, "Lock position", prefs.locked)),
            Action((Reset, "Reset position", false)),
            Separator,
        ]);
        if let Some(command) = state.persistence.startup_command() {
            let registration = state.persistence.registration;
            let title = match registration {
                Registration::Disabled => "Recheck startup (disabled by Windows)",
                Registration::Blocked => "Recheck startup (blocked by Windows)",
                Registration::Foreign => "Recheck startup (entry in use)",
                Registration::Unreadable => "Recheck startup (unavailable)",
                _ if matches!(command, RetryStartup(_)) => "Start with Windows (retry)",
                _ => "Start with Windows",
            };
            items.push(Action((
                command,
                title,
                registration == Registration::Enabled,
            )));
        }
        items.push(Action((Exit, "Exit WinPrompt", false)));
        items
    }

    fn menu(&mut self, mut point: POINT) -> Effect {
        if self.reviewing() {
            self.dismiss_review();
            self.dispatch(Event::Command(Command::Collapse));
        } else if self.state.persistence.reviewing() {
            self.dispatch(Event::DismissReload);
        }
        self.cancel();
        self.dispatch(Event::Hold(true));
        let keyboard = point.x == -1 && point.y == -1;
        if keyboard && self.state.focus.is_some() {
            point = POINT {
                x: self.bounds.left + 24,
                y: self.bounds.top + 44,
            };
        }
        let selection = self.tray.menu(point, &Self::items(&self.state));
        self.dispatch(Event::Hold(false));
        if matches!(selection, Ok(Some(Command::Open))) {
            self.session.resolve_unknown();
        }
        self.resample();
        self.set_keyboard_cues(keyboard);
        match selection {
            Ok(Some(command @ (Command::SignIn | Command::RecoverPreferences))) => {
                self.request_confirmation(command);
                Effect::None
            }
            Ok(Some(command)) => {
                let result = self.dispatch(Event::Command(command));
                if command == Command::Reset {
                    self.resolve_monitor();
                    self.resample();
                }
                result
            }
            Ok(None) => Effect::None,
            Err(_) => {
                crate::platform::report("Could not open the tray menu.");
                Effect::None
            }
        }
    }

    fn scale(&self) -> f32 {
        self.monitor.scale() * self.state.prefs.widget_scale.factor()
    }

    fn hover(&mut self, command: Option<Command>) {
        if self.hover != command {
            self.host.dismiss_tooltip();
            if let Some(target) = command {
                self.host.track_pointer(
                    target == Command::Open && self.drag.is_none() && self.pressed.is_none(),
                );
            }
            self.hover = command;
            self.paint = true;
        }
    }

    fn pointer_scroll(&mut self, amount: f32) {
        self.set_keyboard_cues(false);
        self.scroll(amount);
    }

    fn scroll(&mut self, amount: f32) {
        if self.drag.is_none() && self.layout.scroll(amount) {
            self.motion.retain_meters(&self.layout);
            self.hover = None;
            self.pressed = None;
            self.paint = true;
            self.scrolled = true;
            if let Some(focus) = self.state.focus
                && self
                    .layout
                    .targets
                    .iter()
                    .find(|t| t.command == Some(focus))
                    .is_some_and(|t| {
                        self.layout
                            .visible(t.bounds)
                            .is_none_or(|b| b.h + 0.5 < t.bounds.h)
                    })
                && let Some(&first) = self.layout.tabs.first()
            {
                self.dispatch(Event::Focus(first));
            }
        }
    }

    fn cancel(&mut self) {
        if self.hover == Some(Command::Open) {
            self.hover(None);
        }
        if self.drag.take().is_some() {
            self.dispatch(Event::Hold(false));
            self.resolve_monitor();
        }
        self.paint |= self.pressed.take().is_some();
        self.host.capture(false);
    }

    fn update_drag(&mut self, point: POINT) -> bool {
        if !self.drag.as_mut().is_some_and(|drag| drag.update(point)) {
            return false;
        }
        self.set_drag_monitor(Monitor::at(point))
    }

    fn set_drag_monitor(&mut self, monitor: Option<Monitor>) -> bool {
        let Some(monitor) = monitor else {
            self.cancel();
            return false;
        };
        self.paint |= self.pressed.take().is_some();
        if !self.monitor.same_device(&monitor) {
            self.frame_interval = monitor.frame_interval();
        }
        self.monitor = monitor;
        true
    }

    fn pressed_button(&self) -> Option<Command> {
        match self.pressed {
            Some(Press::Button(command)) => Some(command),
            _ => None,
        }
    }

    fn pointer(&mut self, action: Pointer, point: POINT) {
        let scale = self.scale();
        let local = (point.x - self.bounds.left, point.y - self.bounds.top);
        let hit = self.layout.hit(local, scale).and_then(|t| t.command);
        let background = matches!(action, Pointer::Down | Pointer::Up)
            && hit.is_none()
            && self.view.as_ref().is_some_and(|view| {
                view.form == Form::Expanded && view.page == crate::app::Page::Summary
            })
            && self.layout.contains_pixel(local, scale);

        match action {
            Pointer::Down => {
                self.set_keyboard_cues(false);
                self.host.dismiss_tooltip();
                if !self.state.prefs.locked && self.layout.drag.contains_pixel(local, scale) {
                    self.dispatch(Event::Hold(true));
                    self.drag = Some(Drag::begin(point, self.bounds, &self.monitor));
                }
                self.pressed = if background {
                    let area = self
                        .drag
                        .as_ref()
                        .map_or_else(|| ClickArea::new(point, &self.monitor), |drag| drag.click);
                    Some(Press::Background(area))
                } else {
                    hit.map(Press::Button)
                };
                self.hover(hit);
                self.paint = true;
                self.host.capture(true);
            }
            Pointer::Move { left_down } => {
                if let Some(Press::Background(area)) = self.pressed
                    && (!left_down || !area.contains(point))
                {
                    self.pressed = None;
                }
                self.hover(hit);
                let previous = self.monitor.bounds;
                if self.update_drag(point) && self.monitor.bounds != previous {
                    self.resample();
                }
            }
            Pointer::Hover => {
                // A queued hover cannot reopen a retired target or interrupt a press.
                if self.hover == hit
                    && hit == Some(Command::Open)
                    && self.drag.is_none()
                    && self.pressed.is_none()
                    && let Some(view) = &self.view
                {
                    self.host.show_tooltip(point, &view.description());
                }
            }
            Pointer::Up => {
                self.hover(hit);
                // The button-up itself may cross a monitor boundary. Use the
                // held form's final size before saving its nearest corner.
                let moved = self.update_drag(point);
                let start = self.start;
                if moved && self.refresh_layout(|| start.elapsed()).is_err() {
                    self.drawing_error();
                    return;
                }
                let command = match self.pressed {
                    Some(Press::Button(button)) if hit == Some(button) => Some(button),
                    Some(Press::Background(area)) if background && area.contains(point) => {
                        Some(Command::Collapse)
                    }
                    _ => None,
                };
                self.dispatch(Event::Hold(false));
                if moved {
                    // Suppression must still be able to cancel the preview.
                    self.resample();
                }
                let size = pixel_size(self.layout.width, self.layout.height, self.scale());
                let anchor = self
                    .drag
                    .take()
                    .and_then(|drag| drag.finish(&self.monitor, size));
                self.cancel();
                if let Some(anchor) = anchor {
                    self.dispatch(Event::Moved(anchor));
                } else if let Some(command) = command {
                    self.set_keyboard_cues(false);
                    self.dispatch(Event::Command(command));
                }
            }
        }
    }

    fn settings_busy(&self) -> bool {
        self.state.sample.is_none()
            && (self.state.persistence.loading() || self.state.persistence.reviewed().is_some())
    }

    fn refresh_layout(&mut self, elapsed: impl FnOnce() -> Duration) -> Result<bool> {
        let work = self.monitor.work;
        let width = (work.right - work.left) as f32 / self.scale();
        let height = (work.bottom - work.top) as f32 / self.scale();
        let area_changed = self.available != (width, height);
        let refresh = std::mem::take(&mut self.refresh_view) || self.view.is_none() || area_changed;
        let projection = refresh
            .then(|| View::new(&self.state))
            .filter(|view| area_changed || self.view.as_ref() != Some(view));
        if refresh {
            let now = self.state.clock.now.unix;
            self.next_label = self.state.label_tick().map(|delay| {
                now.saturating_add(i64::try_from(delay.as_secs()).unwrap_or(i64::MAX))
            });
        }

        let changed = projection.is_some();
        if let Some(mut view) = projection {
            if let Some(warning) = self.state.persistence.warning() {
                self.tray.update(warning);
            } else {
                self.tray.update(&view.tray_summary());
            }
            let previous = self.view.as_ref();
            let same = previous.is_some_and(|last| {
                last.page == view.page
                    && last.form == view.form
                    && last.page_index == view.page_index
            });
            let period_changed = previous.is_some_and(|old| old.period != view.period);
            let offset = if same { self.layout.offset() } else { 0.0 };
            let animate = self.animation_interval().is_some() && !area_changed;
            let text = match &mut self.text {
                Some(text) => text,
                None => self.text.insert(Text::new()?),
            };
            let mut next = Layout::measure_in(
                &view,
                text,
                (width, height),
                self.display.text,
                !self.display.contrast,
            )?;
            self.available = (width, height);
            let limit = if view.page == crate::app::Page::Summary {
                height
            } else {
                height.min(480.0)
            };
            fit_view(&mut self.state, &mut view, &mut next, limit, offset);
            self.paint |= area_changed
                || !same
                || self.motion.moving()
                || previous.is_some_and(|old| old.focus != view.focus)
                || !self.layout.same_paint(&next);
            if self.hover == Some(Command::Open) {
                self.host.dismiss_tooltip();
                if area_changed || !same || period_changed || next.drag != self.layout.drag {
                    self.hover = None;
                    self.paint = true;
                }
            }
            self.pressed = self.pressed.filter(|press| {
                same && match *press {
                    Press::Button(button) => visible_command(&next, Some(button)).is_some(),
                    Press::Background(_) => !area_changed,
                }
            });

            let now = elapsed();
            let expanding = view.form == Form::Expanded;
            if animate && previous.is_some_and(|old| old.changes_form(&view)) {
                let anchor = &self.state.prefs.anchor;
                self.motion.change_form(
                    now,
                    std::mem::take(&mut self.layout),
                    &next,
                    expanding,
                    (anchor.right, anchor.bottom),
                );
                self.host.access.update(Default::default());
                self.hover = None;
            } else if !same || area_changed {
                self.motion = Motion::default();
                self.hover = None;
            } else if animate && !self.motion.moving() {
                self.motion.update_meters(now, &self.layout, &next);
                if period_changed {
                    self.motion.select(now, &self.layout, &next);
                }
            }

            // Keep the submitted geometry, including on a simultaneous reversal.
            // Rebuild only the side of the fade that could still show old facts.
            if animate
                && self.motion.moving()
                && !previous.is_some_and(|old| old.can_reuse_outgoing(&view))
                && let Some(old) = self.motion.refresh_form(now, &next)
            {
                let form = if expanding {
                    Form::Compact
                } else {
                    Form::Expanded
                };
                let mut other = Layout::measure_form(
                    &view,
                    form,
                    text,
                    self.available,
                    self.display.text,
                    !self.display.contrast,
                )?;
                other.fit(height, old.offset(), None);
                *old = other;
            }
            self.layout = next;
            self.view = Some(view);
            self.host.scrolling(self.layout.scrollable());
        }
        Ok(changed)
    }

    fn present(&mut self) -> Result<()> {
        let start = self.start;
        self.present_at(|| start.elapsed()).map(drop)
    }

    fn present_at(&mut self, elapsed: impl Fn() -> Duration) -> Result<bool> {
        let policy = self.state.presentation();
        // A display change may allow recovery. Finish a pending native review
        // before restoring the widget, even if a retry is already scheduled.
        let failed = self.state.drawing_failed && (!self.retry_render || self.reviewing());
        if policy.form == Form::Hidden || failed || self.settings_busy() {
            if self.drag.is_some() || self.pressed.is_some() {
                self.cancel();
            }
            self.motion = Motion::default();
            self.host.hide();
            if self.view.take().is_some() {
                self.renderer.hide();
                self.layout = Layout::default();
                if let Some(text) = &mut self.text {
                    text.clear();
                }
            }
            self.next_label = None;
            self.hover = None;
            if self.refresh_view {
                self.status_tip();
            }
            self.refresh_view = false;
            return Ok(false);
        }

        let changed = self.refresh_layout(&elapsed)?;
        let view = self.view.as_ref().ok_or(E_FAIL)?;
        let layout = &self.layout;
        let now = elapsed();
        let moving = self.motion.moving();
        let due = self.motion.delay(now) == Some(Duration::ZERO);
        if self.paint || due {
            let interval = self.animation_interval();
            self.motion
                .sample(now, interval, self.hover, self.pressed_button());
        }

        let shape = self.motion.shape(layout);
        let scale = self.scale();
        let pixels = pixel_size(shape.width, shape.height, scale);
        let anchor = self
            .drag
            .as_mut()
            .and_then(|drag| drag.destination(&self.monitor, pixels))
            .unwrap_or(&self.state.prefs.anchor);
        let bounds = self.monitor.place(anchor, pixels);
        let size = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let radius = shape.outline(size, scale).radius;
        let moved = bounds != self.bounds;
        let resized = size
            != (
                self.bounds.right - self.bounds.left,
                self.bounds.bottom - self.bounds.top,
            );

        let submit = self.paint || resized || due;
        if submit {
            let frame = Frame {
                layout,
                size,
                scale,
                motion: &self.motion,
                focus: self.focus_cue(),
            };
            self.renderer.present(
                self.host.widget(),
                &frame,
                self.display.contrast,
                self.state.prefs.transparency,
            )?;
            #[cfg(test)]
            {
                self.submitted_focus = frame.focus;
                if let Some(probe) = &mut self.frame_probe {
                    probe.rendered(frame.focus);
                }
            }
            self.paint = false;
        }

        let activate = std::mem::take(&mut self.activate);
        self.host
            .place(bounds, radius, policy.topmost, policy.interactive, activate)?;
        self.bounds = bounds;
        if !self.motion.moving() && (changed || moved || activate || self.scrolled || moving) {
            self.publish(view);
            self.scrolled = false;
        }
        if self.retry_render {
            self.retry_render = false;
            self.dispatch(Event::DrawingFailed(false));
        }
        Ok(submit)
    }
}

fn visible_command(layout: &Layout, command: Option<Command>) -> Option<Command> {
    let command = command?;
    let target = layout.targets.iter().find(|t| t.command == Some(command))?;
    layout.visible(target.bounds)?;
    Some(command)
}

fn fit_view(state: &mut AppState, view: &mut View, layout: &mut Layout, height: f32, offset: f32) {
    // A worker reply or Back can remove the focused action. Restore the fixed
    // header before scrolling so paint, keyboard input and UIA agree at once.
    if let Some(command) = view.focus
        && !layout.targets.iter().any(|t| t.command == Some(command))
        && let Some(&first) = layout.tabs.first()
    {
        state.update_at(Event::Focus(first), &layout.tabs, state.clock.clone());
        view.focus = state.focus;
    }

    layout.fit(height, offset, view.focus);
}

fn system_zone() -> TimeZone {
    TimeZone::try_system_with_tz_env(None).unwrap_or_else(|_| TimeZone::unknown())
}

#[cfg(test)]
#[path = "../../tests/support/compact.rs"]
mod compact;

#[cfg(test)]
#[path = "../../tests/support/first_frame.rs"]
mod first_frame;

#[cfg(test)]
#[path = "../../tests/support/refresh.rs"]
mod refresh;

#[cfg(test)]
#[path = "../../tests/support/settings.rs"]
mod settings;

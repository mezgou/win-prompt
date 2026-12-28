mod automation;

use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use windows::Win32::Foundation::{E_FAIL, POINT, RECT};
use windows::core::Result;

use super::workers::Workers;
use crate::app::connection::Clock;
use crate::app::preferences::{Problem, ReadError};
use crate::app::presentation::Form;
use crate::app::schedule::Now;
use crate::app::view::{Sample, View};
use crate::app::{AppState, Command, Effect, Event};
use crate::domain::account::Failure;
use crate::platform::Display;
use crate::platform::desktop::DesktopObserver;
use crate::platform::local::Directory;
use crate::platform::placement::{Drag, Monitor};
use crate::platform::shell::{MenuItem, Tray};
use crate::platform::window::{self, DESKTOP, Host, Key, Pointer};
use crate::render::{Frame, Layout, Renderer, Text};

// Drop order is ownership order. Release hooks, graphics and tray before HWNDs.
pub(super) struct Ui {
    observer: DesktopObserver,
    renderer: Renderer,
    tray: Tray,
    host: Host,
    state: AppState,
    start: Instant,
    zone: TimeZone,
    monitor: Monitor,
    display: Display,
    bounds: RECT,
    layout: Layout,
    text: Text,
    view: Option<View>,
    refresh_view: bool,
    next_label: Option<i64>,
    drag: Option<Drag>,
    hover: Option<Command>,
    pressed: Option<Command>,
    paint: bool,
    scrolled: bool,
    available_height: f32,
    activate: bool,
    drawing_failed: bool,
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
            state,
            start: Instant::now(),
            zone: system_zone(),
            monitor,
            display: Display::read(),
            bounds: RECT::default(),
            layout: Layout::default(),
            text: Text::new()?,
            view: None,
            refresh_view: true,
            next_label: None,
            drag: None,
            hover: None,
            pressed: None,
            paint: true,
            scrolled: false,
            available_height: 0.0,
            activate: false,
            drawing_failed: false,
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
        let mut exiting = false;
        self.resample();
        loop {
            if let Some(workers) = &mut workers {
                self.service(workers, exiting);
                if exiting {
                    if self.state.settled() && workers.shutdown() {
                        return Ok(());
                    }
                    self.host.next(Some(workers.signal()), None)?;
                    continue;
                }
                if self.state.persistence.loading() {
                    let event = self.host.next(Some(workers.signal()), None)?;
                    exiting = self.handle(event) == Effect::Exit;
                    continue;
                }
            }
            if !self.tray.registered
                && !self.state.desktop.suppressed()
                && self.state.presentation().form == Form::Hidden
            {
                self.dispatch(Event::Command(Command::Open));
            }
            if self.present().is_err() {
                self.host.hide();
                if !self.tray.registered {
                    return Err("Both the widget and the notification area are unavailable.");
                }
                self.drawing_failed = true;
                self.tray
                    .update("WinPrompt · Could not draw widget. Open to retry.");
            }

            let timeout = workers.as_ref().and_then(|workers| self.deadline(workers));
            let event = self
                .host
                .next(workers.as_ref().map(Workers::signal), timeout)?;
            if self.handle(event) == Effect::Exit {
                self.host.hide();
                if workers.is_none() {
                    return Ok(());
                }
                exiting = true;
            }
        }
    }

    fn service(&mut self, workers: &mut Workers, exiting: bool) {
        for event in workers.drain() {
            let loading = self.state.persistence.loading();
            self.dispatch(event);
            if loading {
                self.resolve_monitor();
                self.resample();
            }
        }

        if !exiting {
            self.dispatch(Event::Tick);
        }
        workers.history(if exiting {
            None
        } else {
            self.state.history.plan()
        });
        if let Some(pending) = self.state.pending()
            && let Some(event) = workers.submit(pending)
        {
            self.dispatch(event);
        }

        if exiting {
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
            self.refresh_view = true;
            self.state
                .update_at(Event::Started(request), &self.layout.tabs, clock);
            if !started {
                self.dispatch(Event::Observed(request, Err(Failure::Transport)));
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
        let before = self.state.page;
        let had_usage = self.state.history.latest.is_some();
        let previous = self.state.persistence.problem;
        let forget = matches!(
            event,
            Event::Observed(..) | Event::Command(Command::Disconnect)
        );
        self.refresh_view |= !matches!(event, Event::Tick | Event::Accepted(_) | Event::Moved(_));
        let clock = Clock {
            now: Now {
                unix: Timestamp::now().as_second(),
                elapsed: self.start.elapsed(),
            },
            zone: self.zone.clone(),
        };
        self.refresh_view |= clock.now.unix < self.state.clock.now.unix
            || self.next_label.is_some_and(|at| clock.now.unix >= at);
        let effect = self.state.update_at(event, &self.layout.tabs, clock);
        if had_usage != self.state.history.latest.is_some() {
            self.refresh_view = true;
        }
        if forget || before != self.state.page || (had_usage && self.state.history.latest.is_none())
        {
            self.text.clear();
        }
        if self.state.persistence.problem != previous {
            self.status_tip();
        }
        if effect == Effect::Activate {
            self.activate = true;
            self.retry();
        }
        effect
    }

    fn status_tip(&mut self) {
        if let Some(problem) = self.state.persistence.problem {
            self.tray.update(problem.label());
        } else if let Some(view) = &self.view {
            self.tray.update(&view.description());
        } else {
            self.tray.update("WinPrompt");
        }
    }

    fn retry(&mut self) {
        self.renderer.retry();
        self.drawing_failed = false;
        self.paint = true;
    }

    fn handle(&mut self, event: window::Event) -> Effect {
        use window::Event as Input;

        match event {
            Input::Wake => {}
            Input::TaskbarCreated => {
                self.tray.add();
                self.observer.explorer_restarted();
                self.resample();
            }
            Input::Display => {
                self.zone = system_zone();
                self.display = Display::read();
                self.resolve_monitor();
                self.retry();
                self.resample();
            }
            Input::Desktop => self.resample(),
            Input::Repaint => self.paint = true,
            Input::Clock => {
                self.zone = system_zone();
                self.dispatch(Event::ClockChanged);
                self.resample();
            }
            Input::Lock(locked) => {
                if !locked {
                    self.zone = system_zone();
                }
                let mut next = self.state.desktop;
                next.locked = locked;
                self.observe(next);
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
            Input::Command(command) => {
                self.resample();
                return self.dispatch(Event::Command(command));
            }
            Input::Pointer(action, point) => self.pointer(action, point),
            Input::Wheel(delta) => self.scroll(-f32::from(delta) * 0.5),
            Input::Pan(pixels) => self.scroll(pixels as f32 / self.scale()),
            Input::Leave => self.hover(None),
            Input::Cancel => self.cancel(),
            Input::Automation(action) => self.automation(action),
            Input::Key(key) => {
                let event = match key {
                    Key::Page(forward) | Key::Edge(forward) => {
                        let amount = if matches!(key, Key::Edge(_)) {
                            f32::MAX
                        } else {
                            (self.layout.height - 98.0).max(16.0)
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
                    Key::Invoke => match self.state.focus {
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
        self.observe(self.state.desktop);
    }

    fn observe(&mut self, mut observation: crate::app::presentation::Desktop) {
        let current = self.observer.resample(self.monitor.bounds);
        observation.desktop = current.desktop;
        observation.fullscreen = current.fullscreen;
        observation.presenting = current.presenting;
        if observation.suppressed() {
            self.cancel();
            self.activate = false;
        }

        self.dispatch(Event::Desktop {
            observation,
            external_change: current.external_change,
        });
    }

    fn resolve_monitor(&mut self) {
        if let Some(monitor) = Monitor::resolve(&self.state.prefs.anchor) {
            self.monitor = monitor;
        }
    }

    fn items(&self) -> Vec<MenuItem> {
        use Command::*;

        let prefs = &self.state.prefs;
        let mut items = vec![Some((Open, "Open WinPrompt", false))];
        if self.state.sample.is_none() && self.state.persistence.loading() {
            items.push(Some((Exit, "Exit WinPrompt", false)));
            return items;
        }
        let connection = &self.state.connection;
        if prefs.account.is_some() || prefs.history.is_some() {
            items.push(Some((Refresh, "Refresh", false)));
        }
        if prefs.account.is_some() {
            items.push(None);
            if connection.signing_in() {
                items.push(Some((CancelSignIn, "Cancel sign-in", false)));
            } else if connection.signed_out() {
                items.push(Some((SignIn, "Sign in with ChatGPT…", false)));
            }
            items.push(Some((Disconnect, "Disconnect from Codex", false)));
        } else if self.state.may_connect() {
            items.push(None);
            items.push(Some((Connect, "Connect to Codex…", false)));
        }
        if self.state.may_enable_history() {
            items.push(None);
            let title = if self.state.prefs.history_paused {
                "Confirm history folder…"
            } else if prefs.history.is_some() {
                "Rebuild local index…"
            } else {
                "Enable local history…"
            };
            items.push(Some((EnableHistory, title, false)));
        }
        if prefs.history.is_some() {
            if items
                .last()
                .is_none_or(|last| !matches!(last, Some((EnableHistory, _, _))))
            {
                items.push(None);
            }
            items.push(Some((
                DisableHistory,
                "Disable and clear local history…",
                false,
            )));
        } else if self.state.history.cleanup_failed {
            items.push(None);
            items.push(Some((RetryCleanup, "Retry cleanup", false)));
        }
        if let Some(problem) = self.state.persistence.problem {
            match problem {
                Problem::Read(ReadError::Invalid | ReadError::Newer) => items.push(Some((
                    RecoverPreferences,
                    "Reset unreadable settings…",
                    false,
                ))),
                Problem::Read(ReadError::Unreadable) => {
                    items.push(Some((RetryPreferences, "Retry loading settings", false)))
                }
                Problem::Write => {
                    items.push(Some((RetryPreferences, "Retry saving settings", false)))
                }
                Problem::Startup | Problem::Worker => {}
            }
        }
        items.extend([
            None,
            Some((Hybrid, "Hybrid", !prefs.tray_only)),
            Some((TrayOnly, "Tray only", prefs.tray_only)),
            Some((Quiet, "Quiet mode", prefs.quiet)),
            None,
            Some((Lock, "Lock position", prefs.locked)),
            Some((Reset, "Reset position", false)),
            None,
        ]);
        if self.state.persistence.writable()
            && let Some(enabled) = self.state.persistence.registered
        {
            items.push(Some((Startup, "Start with Windows", enabled)));
        }
        items.push(Some((Exit, "Exit WinPrompt", false)));
        items
    }

    fn menu(&mut self, mut point: POINT) -> Effect {
        self.cancel();
        self.dispatch(Event::Hold(true));
        if point.x == -1 && point.y == -1 && self.state.focus.is_some() {
            point = POINT {
                x: self.bounds.left + 24,
                y: self.bounds.top + 44,
            };
        }
        let selection = self.tray.menu(point, &self.items());
        self.dispatch(Event::Hold(false));
        self.resample();
        match selection {
            Ok(Some(command)) => {
                if command == Command::SignIn
                    && !crate::platform::confirm(
                        "Open ChatGPT sign-in in your browser? Signing in also updates other clients using this Codex folder.",
                    )
                {
                    return Effect::None;
                }
                if command == Command::RecoverPreferences
                    && !crate::platform::confirm(
                        "Replace the saved settings with defaults? Account and history access will be off. This cannot be undone.",
                    )
                {
                    return Effect::None;
                }
                let result = self.dispatch(Event::Command(command));
                if matches!(command, Command::Reset | Command::RecoverPreferences) {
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
        self.monitor.scale() * self.display.text
    }

    fn hover(&mut self, command: Option<Command>) {
        if self.hover != command {
            self.hover = command;
            self.paint = true;
        }
    }

    fn scroll(&mut self, amount: f32) {
        if self.drag.is_none() && self.layout.scroll(amount) {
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
        if self.drag.take().is_some() {
            self.dispatch(Event::Hold(false));
            self.resolve_monitor();
        }
        self.paint |= self.pressed.take().is_some();
        self.host.capture(false);
    }

    fn pointer(&mut self, action: Pointer, point: POINT) {
        let scale = self.scale();
        let local = (
            (point.x - self.bounds.left) as f32 / scale,
            (point.y - self.bounds.top) as f32 / scale,
        );
        let hit = self.layout.hit(local).and_then(|t| t.command);
        self.hover(hit);

        match action {
            Pointer::Down => {
                if !self.state.prefs.locked && self.layout.drag.contains(local) {
                    self.dispatch(Event::Hold(true));
                    self.drag = Some(Drag::begin(point, self.bounds, &self.monitor));
                }
                self.pressed = hit;
                self.paint = true;
                self.host.capture(true);
            }
            Pointer::Move => {
                if let Some(drag) = &mut self.drag
                    && let Some(monitor) = Monitor::at(point)
                {
                    let size = (
                        self.layout.width * self.display.text,
                        self.layout.height * self.display.text,
                    );
                    drag.update(point, &monitor, size);
                    if drag.destination.is_some() {
                        self.monitor = monitor;
                        self.paint |= self.pressed.take().is_some();
                    }
                }
            }
            Pointer::Up => {
                let pressed = self.pressed;
                let anchor = self.drag.take().and_then(|drag| drag.destination);
                self.dispatch(Event::Hold(false));
                self.cancel();
                if let Some(anchor) = anchor {
                    self.dispatch(Event::Moved(anchor));
                    self.resample();
                } else if let Some(command) = hit
                    && pressed == Some(command)
                {
                    self.dispatch(Event::Command(command));
                }
            }
        }
    }

    fn present(&mut self) -> Result<()> {
        let policy = self.state.presentation();
        if policy.form == Form::Hidden || self.drawing_failed {
            self.host.hide();
            if self.view.take().is_some() {
                self.layout = Layout::default();
                self.text.clear();
            }
            self.next_label = None;
            self.hover = None;
            if self.refresh_view && !self.drawing_failed {
                self.status_tip();
            }
            self.refresh_view = false;
            return Ok(());
        }

        let refresh = std::mem::take(&mut self.refresh_view) || self.view.is_none();
        let projection = refresh.then(|| View::new(&self.state));
        if refresh {
            let now = self.state.clock.now.unix;
            self.next_label = self.state.label_tick().map(|delay| {
                now.saturating_add(i64::try_from(delay.as_secs()).unwrap_or(i64::MAX))
            });
        }
        let view = projection.as_ref().or(self.view.as_ref()).ok_or(E_FAIL)?;
        let work = self.monitor.work;
        let height = (work.bottom - work.top) as f32 / self.scale();
        let changed =
            (refresh && self.view.as_ref() != Some(view)) || self.available_height != height;
        if changed {
            if let Some(problem) = self.state.persistence.problem {
                self.tray.update(problem.label());
            } else {
                self.tray.update(&view.description());
            }
            let previous = self.view.as_ref();
            let same = previous.is_some_and(|last| {
                last.page == view.page
                    && last.compact == view.compact
                    && last.page_index == view.page_index
            });
            let reveal = !same || previous.is_some_and(|last| last.focus != view.focus);
            let offset = if same { self.layout.offset() } else { 0.0 };
            self.layout = Layout::measure(view, &mut self.text)?;
            self.available_height = height;
            let limit = if view.page == crate::app::Page::Summary {
                height
            } else {
                height.min(480.0)
            };
            self.layout.fit(limit, offset);
            if reveal && let Some(focus) = view.focus {
                self.layout.show(focus);
            }
            self.host.scrolling(self.layout.scrollable());
            self.paint = true;
        }

        let layout = &self.layout;
        let anchor = self
            .drag
            .as_ref()
            .and_then(|d| d.destination.as_ref())
            .unwrap_or(&self.state.prefs.anchor);
        let bounds = self.monitor.place(
            anchor,
            layout.width * self.display.text,
            layout.height * self.display.text,
        );
        let size = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let scale = self.scale();
        let radius = (scale * layout.radius).round() as i32;
        let moved = bounds != self.bounds;
        let resized = size
            != (
                self.bounds.right - self.bounds.left,
                self.bounds.bottom - self.bounds.top,
            );
        if self.paint || resized {
            let frame = Frame {
                layout,
                size,
                scale,
                hover: self.hover,
                pressed: self.pressed,
                focus: view.focus,
            };
            self.renderer
                .present(self.host.widget(), &frame, self.display.contrast)?;
            self.paint = false;
        }

        let activate = std::mem::take(&mut self.activate);
        self.host
            .place(bounds, radius, policy.topmost, policy.interactive, activate)?;
        self.bounds = bounds;
        if changed || moved || activate || self.scrolled {
            self.publish(view, radius);
            self.scrolled = false;
            if projection.is_some() {
                self.view = projection;
            }
        }
        Ok(())
    }
}

fn system_zone() -> TimeZone {
    TimeZone::try_system_with_tz_env(None).unwrap_or_else(|_| TimeZone::unknown())
}

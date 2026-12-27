mod automation;

use windows::Win32::Foundation::{E_FAIL, POINT, RECT};
use windows::core::Result;

use crate::app::presentation::Form;
use crate::app::view::{Sample, View};
use crate::app::{AppState, Command, Effect, Event};
use crate::platform::Display;
use crate::platform::desktop::DesktopObserver;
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
    monitor: Monitor,
    display: Display,
    bounds: RECT,
    layout: Layout,
    text: Text,
    view: Option<View>,
    drag: Option<Drag>,
    hover: Option<Command>,
    pressed: Option<Command>,
    paint: bool,
    activate: bool,
    drawing_failed: bool,
}

impl Ui {
    pub(super) fn new(sample: Option<Sample>, hidden: bool) -> Result<Self> {
        let host = Host::new()?;
        let mut tray = Tray::new(host.hwnd())?;
        tray.add();

        let observer = DesktopObserver::new(host.hwnd(), DESKTOP)?;
        let mut state = AppState::default();
        state.sample = sample;
        state.prefs.tray_only = hidden;
        let monitor = Monitor::resolve(&state.prefs.anchor).ok_or(E_FAIL)?;
        Ok(Self {
            observer,
            renderer: Renderer::default(),
            tray,
            host,
            state,
            monitor,
            display: Display::read(),
            bounds: RECT::default(),
            layout: Layout::default(),
            text: Text::new()?,
            view: None,
            drag: None,
            hover: None,
            pressed: None,
            paint: true,
            activate: false,
            drawing_failed: false,
        })
    }

    pub(super) fn run(&mut self) -> std::result::Result<(), &'static str> {
        self.resample();
        loop {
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

            let event = self.host.next()?;
            if self.handle(event) == Effect::Exit {
                self.host.hide();
                return Ok(());
            }
        }
    }

    fn dispatch(&mut self, event: Event) -> Effect {
        let effect = self.state.update(event, &self.layout.tabs);
        if effect == Effect::Activate {
            self.activate = true;
            self.retry();
        }
        effect
    }

    fn retry(&mut self) {
        self.renderer.retry();
        self.drawing_failed = false;
        self.paint = true;
    }

    fn handle(&mut self, event: window::Event) -> Effect {
        use window::Event as Input;

        match event {
            Input::TaskbarCreated => {
                self.tray.add();
                self.observer.explorer_restarted();
                self.resample();
            }
            Input::Display => {
                self.display = Display::read();
                self.resolve_monitor();
                self.retry();
                self.resample();
            }
            Input::Desktop | Input::Clock => self.resample(),
            Input::Lock(locked) => {
                self.state.desktop.locked = locked;
                self.resample();
            }
            Input::Suspend(suspended) => {
                self.state.desktop.suspended = suspended;
                self.resample();
            }
            Input::Menu(point) => return self.menu(point),
            Input::Command(command) => {
                self.resample();
                return self.dispatch(Event::Command(command));
            }
            Input::Pointer(action, point) => self.pointer(action, point),
            Input::Leave => self.hover(None),
            Input::Cancel => self.cancel(),
            Input::Automation(action) => self.automation(action),
            Input::Key(key) => {
                let event = match key {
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
        let current = self.observer.resample(self.monitor.bounds);
        let mut observation = self.state.desktop;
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
        vec![
            Some((Open, "Open WinPrompt", false)),
            None,
            Some((Hybrid, "Hybrid", !prefs.tray_only)),
            Some((TrayOnly, "Tray only", prefs.tray_only)),
            Some((Quiet, "Quiet mode", prefs.quiet)),
            None,
            Some((Lock, "Lock position", prefs.locked)),
            Some((Reset, "Reset position", false)),
            None,
            Some((Exit, "Exit WinPrompt", false)),
        ]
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
        self.monitor.scale() * self.display.text
    }

    fn hover(&mut self, command: Option<Command>) {
        if self.hover != command {
            self.hover = command;
            self.paint = true;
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
            self.view = None;
            self.hover = None;
            return Ok(());
        }

        let view = View::new(&self.state);
        let changed = self.view.as_ref() != Some(&view);
        if changed {
            self.tray.update(&view.description());
            self.layout = Layout::measure(&view, &mut self.text)?;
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
        if changed || moved || activate {
            self.publish(&view, radius);
            self.view = Some(view);
        }
        Ok(())
    }
}

//! The first matching policy decides placement. Nothing here activates an HWND.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    #[default]
    Hidden,
    Compact,
    Expanded,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Presentation {
    pub(crate) form: Form,
    pub(crate) topmost: bool,
    pub(crate) interactive: bool,
}

/// Round the measured widget once, after combining display and widget scale.
pub(crate) fn pixel_size(width: f32, height: f32, scale: f32) -> (i32, i32) {
    (
        (width * scale).round() as i32,
        (height * scale).round() as i32,
    )
}

/// Rounded widget bounds in physical pixels. A partially covered pixel belongs
/// to the widget, even when its top-left corner falls outside the curve.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Outline {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) radius: f32,
}

impl Outline {
    pub(crate) fn new((width, height): (i32, i32), radius: f32) -> Self {
        Self {
            width,
            height,
            radius: radius.min(width.min(height) as f32 * 0.5).max(0.0),
        }
    }

    /// Both ends of a scanline use its widest cross section. Rounding down
    /// keeps fractional coverage but excludes pixels touching at just a point.
    pub(crate) fn inset(self, row: i32) -> i32 {
        let r = f64::from(self.radius);
        let dy = r - f64::from((row + 1).min(self.height - row));
        if dy <= 0.0 {
            return 0;
        }
        (r - (r * r - dy * dy).sqrt()).floor() as i32
    }

    pub(crate) fn contains(self, x: i32, y: i32) -> bool {
        if !(0..self.height).contains(&y) {
            return false;
        }
        let inset = self.inset(y);
        (inset..self.width - inset).contains(&x)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Desktop {
    pub(crate) desktop: bool,
    pub(crate) fullscreen: bool,
    pub(crate) presenting: bool,
    pub(crate) locked: bool,
    pub(crate) suspended: bool,
}

impl Desktop {
    pub(crate) fn suppressed(self) -> bool {
        self.fullscreen || self.presenting || self.locked || self.suspended
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Anchor {
    pub(crate) monitor: String,
    pub(crate) right: bool,
    pub(crate) bottom: bool,
    pub(crate) x: u32,
    pub(crate) y: u32,
}

impl Default for Anchor {
    fn default() -> Self {
        Self {
            monitor: String::new(),
            right: true,
            bottom: true,
            x: 24,
            y: 24,
        }
    }
}

pub(super) fn presentation(state: &super::AppState) -> Presentation {
    if state.exiting || state.desktop.suppressed() {
        return Presentation::default();
    }
    if let Some(held) = state.held {
        return held;
    }
    if state.visit {
        return Presentation {
            form: Form::Expanded,
            topmost: true,
            interactive: true,
        };
    }
    if state.prefs.tray_only || state.prefs.quiet {
        return Presentation::default();
    }

    let expanded = state.desktop.desktop && !state.collapsed;
    Presentation {
        form: if expanded {
            Form::Expanded
        } else {
            Form::Compact
        },
        topmost: !expanded,
        interactive: false,
    }
}

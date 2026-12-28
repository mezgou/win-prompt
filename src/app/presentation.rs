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

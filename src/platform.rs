pub(crate) mod accessibility;
pub(crate) mod desktop;
pub(crate) mod dispatcher;
pub(crate) mod history;
pub(crate) mod local;
pub(crate) mod placement;
pub(crate) mod process;
pub(crate) mod session;
pub(crate) mod shell;
pub(crate) mod signal;
pub(crate) mod startup;
pub(crate) mod watch;
pub(crate) mod window;

use windows::UI::ViewManagement::UISettings;
use windows::Win32::System::WinRT::RoActivateInstance;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_OK, MessageBoxW, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
};
use windows::core::{HSTRING, Interface, RuntimeName, w};

pub(crate) struct Display {
    pub(crate) text: f32,
    pub(crate) contrast: bool,
    pub(crate) animations: bool,
}

impl Display {
    pub(crate) fn read() -> Self {
        let name = HSTRING::from(UISettings::NAME);
        // SAFETY: Activate in this dispatcher's STA. A cached activation factory
        // may outlive the apartment in which the previous dispatcher used it.
        let settings = unsafe { RoActivateInstance(&name) }
            .and_then(|instance| instance.cast::<UISettings>())
            .ok();
        let text = settings
            .as_ref()
            .and_then(|settings| settings.TextScaleFactor().ok())
            .unwrap_or(1.0) as f32;
        let animations = settings.is_some_and(|s| s.AnimationsEnabled().unwrap_or(false));

        let mut high = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };

        // SAFETY: SPI_GETHIGHCONTRAST writes into this correctly sized stack buffer.
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                high.cbSize,
                Some(std::ptr::from_mut(&mut high).cast()),
                Default::default(),
            )
        };
        let contrast = high.dwFlags.contains(HCF_HIGHCONTRASTON);
        Self {
            text: text.max(1.0),
            contrast,
            animations: animations && !contrast,
        }
    }
}

pub(crate) fn report(message: &'static str) {
    // SAFETY: Both strings outlive this modal call on the initial thread.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("WinPrompt"),
            MB_ICONERROR | MB_OK,
        );
    }
}

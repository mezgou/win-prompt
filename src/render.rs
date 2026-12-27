//! The widget has no frame pump. Present only changes to the retained scene.

mod device;
mod layout;
mod scene;
mod text;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor,
};
use windows::core::Result;

use crate::app::Command;
use device::Device;
pub(crate) use layout::Layout;
pub(crate) use text::Text;

pub(crate) struct Frame<'a> {
    pub(crate) layout: &'a Layout,
    pub(crate) size: (i32, i32),
    pub(crate) scale: f32,
    pub(crate) hover: Option<Command>,
    pub(crate) pressed: Option<Command>,
    pub(crate) focus: Option<Command>,
}

struct Theme {
    contrast: bool,
    base: u32,
    text: u32,
    secondary: u32,
    focus: u32,
    selected: u32,
    selection: u32,
}

impl Theme {
    fn resolve(contrast: bool) -> Self {
        if contrast {
            // SAFETY: All four system color roles are value-only queries.
            unsafe {
                let rgb = |value: u32| value.swap_bytes() >> 8;
                let text = rgb(GetSysColor(COLOR_WINDOWTEXT));
                Self {
                    contrast,
                    text,
                    secondary: text,
                    base: rgb(GetSysColor(COLOR_WINDOW)),
                    focus: text,
                    selected: rgb(GetSysColor(COLOR_HIGHLIGHTTEXT)),
                    selection: rgb(GetSysColor(COLOR_HIGHLIGHT)),
                }
            }
        } else {
            Self {
                contrast,
                base: 0,
                text: 0xf7f8fb,
                secondary: 0xb8bbc5,
                focus: 0xc5dcff,
                selected: 0xffffff,
                selection: 0x323234,
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Renderer {
    device: Option<Device>,
    failed: bool,
}

impl Renderer {
    pub(crate) fn retry(&mut self) {
        self.failed = false;
    }

    pub(crate) fn present(&mut self, hwnd: HWND, frame: &Frame<'_>, contrast: bool) -> Result<()> {
        if self.failed {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }

        let theme = Theme::resolve(contrast);
        for attempt in 0..2 {
            match self.draw(hwnd, frame, &theme) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    self.device = None;
                    if attempt > 0 {
                        self.failed = true;
                        return Err(error);
                    }
                }
            }
        }
        unreachable!("the second draw always returns")
    }

    fn draw(&mut self, hwnd: HWND, frame: &Frame<'_>, theme: &Theme) -> Result<()> {
        if self.device.is_none() {
            self.device = Some(Device::new(hwnd)?);
        }

        self.device
            .as_mut()
            .expect("device was created above")
            .present(frame, theme)
    }
}

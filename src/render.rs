//! Present changes to the retained scene, including finite transitions.

mod backdrop;
mod device;
mod layout;
mod motion;
mod scene;
mod text;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor,
};
use windows::Win32::System::WinRT::RoActivateInstance;
use windows::core::{HSTRING, Interface, Result, RuntimeName};

use crate::app::{Command, EffectMode};
use backdrop::Material;
use device::Device;
pub(crate) use layout::Layout;
pub(crate) use motion::Motion;
pub(crate) use text::Text;

/// Activate on the current STA. A cached factory can survive a previous
/// dispatcher's WinRT teardown and point into an unloaded module.
fn activate<T: RuntimeName + Interface>() -> Result<T> {
    let name = HSTRING::from(T::NAME);
    // SAFETY: The class name lives through activation. WinRT returns an owned
    // inspectable on success and the cast checks the requested interface.
    unsafe { RoActivateInstance(&name)? }.cast()
}

pub(crate) struct Frame<'a> {
    pub(crate) layout: &'a Layout,
    pub(crate) size: (i32, i32),
    pub(crate) scale: f32,
    pub(crate) motion: &'a Motion,
    pub(crate) focus: Option<Command>,
}

impl Frame<'_> {
    fn pixel_radius(&self) -> f32 {
        self.motion
            .shape(self.layout)
            .outline(self.size, self.scale)
            .radius
    }
}

struct Theme {
    material: Material,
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
                    material: Material::Opaque,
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
                material: Material::Opaque,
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

pub(crate) struct Renderer {
    material_message: u32,
    device: Option<Device>,
    failed: bool,
}

impl Renderer {
    pub(crate) fn new(material_message: u32) -> Self {
        Self {
            material_message,
            device: None,
            failed: false,
        }
    }

    pub(crate) fn retry(&mut self) {
        self.failed = false;
        if let Some(device) = &mut self.device {
            device.backdrop.retry();
        }
    }

    pub(crate) fn hide(&mut self) {
        if let Some(device) = &mut self.device {
            device.backdrop.clear();
        }
    }

    pub(crate) fn present(
        &mut self,
        hwnd: HWND,
        frame: &Frame<'_>,
        contrast: bool,
        transparency: EffectMode,
    ) -> Result<()> {
        if self.failed {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }

        for attempt in 0..2 {
            match self.draw(hwnd, frame, contrast, transparency) {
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

    fn draw(
        &mut self,
        hwnd: HWND,
        frame: &Frame<'_>,
        contrast: bool,
        transparency: EffectMode,
    ) -> Result<()> {
        if self.device.is_none() {
            self.device = Some(Device::new(hwnd, self.material_message)?);
        }

        self.device
            .as_mut()
            .expect("device was created above")
            .present(frame, contrast, transparency)
    }
}

//! A single retained Composition target backed by a BGRA Direct2D drawing surface.

#[cfg(test)]
mod lifetime;
#[cfg(test)]
mod material_tests;
#[cfg(test)]
mod tests;

use std::mem::DropGuard;

use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{E_FAIL, HMODULE, HWND, POINT, SIZE};
use windows::Win32::Graphics::Direct2D::{D2D1CreateDevice, ID2D1Device, ID2D1DeviceContext};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::core::{Interface, Result};
use windows_numerics::Vector2;

use super::backdrop::Backdrop;
use super::scene::{Canvas, Images};
use super::{Frame, Theme, activate};
use crate::app::EffectMode;

pub(super) struct Device {
    pub(super) backdrop: Backdrop,
    target: DesktopWindowTarget,
    root: ContainerVisual,
    clip: CompositionRoundedRectangleGeometry,
    sprite: SpriteVisual,
    surface: ICompositionDrawingSurfaceInterop,
    images: Images,
    d3d: ID3D11Device,
    compositor: Compositor,
    size: (i32, i32),
    visible: (i32, i32),
    radius: f32,
}

impl Device {
    pub(super) fn new(hwnd: HWND, material_message: u32) -> Result<Self> {
        let (d3d, d2d) = graphics()?;
        let compositor = activate::<Compositor>()?;
        let desktop: ICompositorDesktopInterop = compositor.cast()?;
        let interop: ICompositorInterop = compositor.cast()?;

        // SAFETY: hwnd belongs to this STA and outlives Device. The graphics
        // device acquires its own reference to the D2D device before returning.
        let (target, graphics) = unsafe {
            (
                desktop.CreateDesktopWindowTarget(hwnd, false)?,
                interop.CreateGraphicsDevice(&d2d)?,
            )
        };

        let root = compositor.CreateContainerVisual()?;
        let clip = compositor.CreateRoundedRectangleGeometry()?;
        root.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;
        target.SetRoot(&root)?;

        let surface = graphics.CreateDrawingSurface2(
            SizeInt32 {
                Width: 1,
                Height: 1,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let sprite = compositor.CreateSpriteVisual()?;
        sprite.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
        root.Children()?.InsertAtTop(&sprite)?;

        Ok(Self {
            backdrop: Backdrop::new(hwnd, material_message, &d3d),
            target,
            root,
            clip,
            sprite,
            surface: surface.cast()?,
            images: Images::default(),
            d3d,
            compositor,
            size: (0, 0),
            visible: (0, 0),
            radius: 0.0,
        })
    }

    pub(super) fn present(
        &mut self,
        frame: &Frame<'_>,
        contrast: bool,
        transparency: EffectMode,
    ) -> Result<()> {
        let size = frame.motion.surface(frame.size, frame.scale);
        // SAFETY: D3D and the interop surface are live, STA-owned objects. Resize
        // runs outside any drawing session and only accepts positive pixel sizes.
        unsafe {
            self.d3d.GetDeviceRemovedReason()?;
            if self.size != size {
                self.surface.Resize(SIZE {
                    cx: size.0,
                    cy: size.1,
                })?;
                let pixels = Vector2 {
                    X: size.0 as f32,
                    Y: size.1 as f32,
                };
                self.sprite.SetSize(pixels)?;
                self.size = size;
            }
        }
        if self.visible != frame.size {
            let visible = Vector2 {
                X: frame.size.0 as f32,
                Y: frame.size.1 as f32,
            };
            self.root.SetSize(visible)?;
            self.clip.SetSize(visible)?;
            self.visible = frame.size;
        }
        let radius = frame.pixel_radius();
        if self.radius != radius {
            self.clip.SetCornerRadius(Vector2 {
                X: radius,
                Y: radius,
            })?;
            self.radius = radius;
        }

        let mut theme = Theme::resolve(contrast);
        theme.material =
            self.backdrop
                .update(&self.compositor, &self.root, frame, contrast, transparency);
        let mut offset = POINT::default();
        // SAFETY: A successful BeginDraw returns an owned device context and atlas
        // offset. EndDraw is balanced even on failure. No context escapes this scope.
        let context: ID2D1DeviceContext = unsafe { self.surface.BeginDraw(None, &mut offset)? };
        let draw = DropGuard::new(&self.surface, |surface| {
            // SAFETY: Error path for the one active drawing session above.
            let _ = unsafe { surface.EndDraw() };
        });

        let mut canvas = Canvas::new(&context, offset, frame.scale, &theme, &mut self.images)?;
        canvas.paint(frame)?;
        let surface = DropGuard::dismiss(draw);
        // SAFETY: We consumed the only end-draw guard and completed drawing.
        unsafe { surface.EndDraw() }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // Direct2D releases cached SVGs and bitmaps through their drawing device.
        // Field destruction would run after Close invalidates the composition surface.
        self.images = Images::default();

        self.backdrop.clear();
        let _ = self.target.Close();
        let _ = self.compositor.Close();
    }
}

fn graphics() -> Result<(ID3D11Device, ID2D1Device)> {
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;

        // SAFETY: D3D selects the default adapter, levels and runtime. It writes
        // the returned COM reference into an initialized Option only on success.
        let result = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        if result.is_ok()
            && let Some(device) = device
        {
            let dxgi: IDXGIDevice = device.cast()?;
            // SAFETY: dxgi is the queried interface of the live BGRA device.
            let d2d = unsafe { D2D1CreateDevice(&dxgi, None)? };
            return Ok((device, d2d));
        }
    }
    Err(E_FAIL.into())
}

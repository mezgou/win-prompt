use std::mem::DropGuard;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, ID2D1Bitmap, ID2D1DeviceContext5, ID2D1RenderTarget,
    ID2D1SvgDocument,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICConvertBitmapSource,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::LoadIconWithScaleDown;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
use windows::core::{Interface, PCWSTR, Result};
use windows_numerics::Matrix3x2;

use super::{Box2, Symbol};

#[derive(Default)]
pub(in crate::render) struct Images {
    lockup: Option<ID2D1SvgDocument>,
    blossom: Option<ID2D1SvgDocument>,
    icon: Option<ID2D1Bitmap>,
    icon_pixels: i32,
}

impl Images {
    pub(super) fn draw(&mut self, dc: &ID2D1RenderTarget, symbol: Symbol, b: Box2) -> Result<()> {
        let (slot, bytes, width, height): (_, &[u8], _, _) = match symbol {
            Symbol::Lockup => (
                &mut self.lockup,
                include_bytes!("../../../resources/brand/chatgpt/OAI_ChatGPT_Lockup_White.svg"),
                1994.0,
                611.0,
            ),
            Symbol::Blossom => (
                &mut self.blossom,
                include_bytes!("../../../resources/brand/chatgpt/OAI_OpenAI-Blossom_White.svg"),
                716.0,
                716.0,
            ),
            _ => return self.icon(dc, b),
        };
        let context: ID2D1DeviceContext5 = dc.cast()?;

        // SAFETY: The stream reads immutable program resources. The document
        // is used only on the creating device. Preserve the atlas transform.
        unsafe {
            if slot.is_none() {
                let stream = SHCreateMemStream(Some(bytes)).ok_or(E_FAIL)?;
                *slot = Some(context.CreateSvgDocument(&stream, D2D_SIZE_F { width, height })?);
            }

            let mut base = Matrix3x2::default();
            dc.GetTransform(&mut base);
            dc.SetTransform(&Matrix3x2 {
                M11: base.M11 * b.w / width,
                M22: base.M22 * b.h / height,
                M31: base.M31 + b.x * base.M11,
                M32: base.M32 + b.y * base.M22,
                ..base
            });
            context.DrawSvgDocument(slot.as_ref());
            dc.SetTransform(&base);
        }
        Ok(())
    }

    fn icon(&mut self, dc: &ID2D1RenderTarget, b: Box2) -> Result<()> {
        let mut matrix = Matrix3x2::default();
        // SAFETY: The target owns the active transform. Direct2D copies the converted
        // pixels into a bitmap on this device before releasing the WIC source.
        unsafe {
            dc.GetTransform(&mut matrix);
            let pixels = (b.w * matrix.M11).round().clamp(1.0, 256.0) as i32;
            if self.icon_pixels != pixels {
                let source = application_icon(pixels)?;
                self.icon = Some(dc.CreateBitmapFromWicBitmap(&source, None)?);
                self.icon_pixels = pixels;
            }
            dc.DrawBitmap(
                self.icon.as_ref(),
                Some(&b.rect()),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        Ok(())
    }
}

fn application_icon(pixels: i32) -> Result<IWICBitmapSource> {
    let resource = PCWSTR(std::ptr::without_provenance(1));
    // SAFETY: The resource ID belongs to this module. The unique icon stays live
    // until WIC has copied it. Release it once even on conversion failure.
    unsafe {
        let handle = LoadIconWithScaleDown(
            Some(GetModuleHandleW(None)?.into()),
            resource,
            pixels,
            pixels,
        )?;
        let icon = DropGuard::new(handle, |icon| {
            let _ = DestroyIcon(icon);
        });
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let wic = factory.CreateBitmapFromHICON(*icon)?;

        // CreateBitmapFromHICON can return straight BGRA. Direct2D needs
        // premultiplied channels for our alpha surface.
        WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &wic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::dispatcher::Dispatcher;

    #[test]
    fn embedded_icon_is_premultiplied_at_the_requested_physical_size() {
        let _dispatcher = Dispatcher::new().unwrap();
        for size in [24, 30, 36, 48] {
            let bitmap = application_icon(size).unwrap();
            let mut width = 0;
            let mut height = 0;

            // SAFETY: The live WIC source copies dimensions into local outputs.
            unsafe {
                bitmap.GetSize(&mut width, &mut height).unwrap();
                assert_eq!(
                    bitmap.GetPixelFormat().unwrap(),
                    GUID_WICPixelFormat32bppPBGRA
                );
            }
            assert_eq!((width, height), (size as u32, size as u32));
        }
    }
}

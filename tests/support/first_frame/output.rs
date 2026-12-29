//! The GPU owns the desktop image. Copy only two six-pixel strips in our test header.

use std::mem::DropGuard;

use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11DeviceContext,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1,
    IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::Interface;

use super::clock::Target;
use super::window::Widget;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Focus {
    Account,
    Collapse,
    Unknown,
}

pub(super) struct Update {
    pub(super) time: u64,
    pub(super) count: u32,
    pub(super) focus: Focus,
}

pub(super) struct Output {
    pub(super) target: Target,
    pub(super) bounds: RECT,
    widget: Widget,
    duplication: IDXGIOutputDuplication,
    context: ID3D11DeviceContext,
    strips: ID3D11Texture2D,
}

fn primary() -> (IDXGIAdapter1, IDXGIOutput1) {
    // SAFETY: The factory and adapters own the interfaces returned by synchronous
    // enumeration. Select the non-rotated display containing the desktop origin.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
        for a in 0.. {
            let adapter = factory.EnumAdapters1(a).expect("missing primary display");
            for i in 0.. {
                let Ok(output) = adapter.EnumOutputs(i) else {
                    break;
                };
                let desc = output.GetDesc().unwrap();
                let area = desc.DesktopCoordinates;
                if desc.AttachedToDesktop.as_bool() && area.left == 0 && area.top == 0 {
                    assert_eq!(desc.Rotation, DXGI_MODE_ROTATION_IDENTITY);
                    return (adapter, output.cast().unwrap());
                }
            }
        }
        unreachable!()
    }
}

impl Output {
    pub(super) fn open(widget: Widget, bounds: RECT) -> Self {
        let (adapter, output) = primary();
        // SAFETY: Use the adapter driving this output, a thread-local immediate context
        // and a one-row BGRA readback texture. All outputs live through their calls.
        unsafe {
            let desc = output.GetDesc().unwrap();
            let area = desc.DesktopCoordinates;
            println!("primary={}x{} dpi=96", area.right, area.bottom);
            assert!(bounds.left >= 0 && bounds.top >= 0);
            assert!(bounds.right <= area.right && bounds.bottom <= area.bottom);
            assert!(bounds.right - bounds.left >= 160 && bounds.bottom - bounds.top >= 60);
            let target = Target::from_output(desc.DeviceName);
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                Default::default(),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .unwrap();
            let device = device.unwrap();
            let mut strips = None;
            device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: 12,
                        Height: 1,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut strips),
                )
                .unwrap();

            widget.check(bounds);
            Self {
                target,
                bounds,
                widget,
                duplication: output.DuplicateOutput(&device).unwrap(),
                context: context.unwrap(),
                strips: strips.unwrap(),
            }
        }
    }

    pub(super) fn next(&self, timeout_ms: u32) -> Option<Update> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: Both outputs live through acquisition. Every successful acquisition
        // is paired with exactly one release on this same thread, including mouse updates.
        let result = unsafe {
            self.duplication
                .AcquireNextFrame(timeout_ms, &mut info, &mut resource)
        };
        if let Err(error) = result {
            assert_eq!(error.code(), DXGI_ERROR_WAIT_TIMEOUT, "lost output");
            return None;
        }
        let _frame = DropGuard::new(&self.duplication, |duplication| {
            // SAFETY: This guard owns one successful acquisition until sampling is over.
            let result = unsafe { duplication.ReleaseFrame() };
            if !std::thread::panicking() {
                result.unwrap();
            }
        });
        if info.LastPresentTime == 0 {
            return None;
        }
        assert!(!info.ProtectedContentMaskedOut.as_bool());
        self.widget.check(self.bounds);
        Some(Update {
            time: info.LastPresentTime.try_into().unwrap(),
            count: info.AccumulatedFrames,
            focus: self.read(&resource.unwrap()),
        })
    }

    fn read(&self, resource: &IDXGIResource) -> Focus {
        let texture: ID3D11Texture2D = resource.cast().unwrap();
        let b = self.bounds;
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: The validated widget is on this unrotated output at 96 DPI.
        // Each in-bounds box fills six adjacent pixels in the staging row. Map
        // synchronizes both copies. Only this thread reads the row before Unmap.
        unsafe {
            for (dst, x, y) in [(0, b.left + 60, b.top + 16), (6, b.right - 41, b.top + 19)] {
                let area = D3D11_BOX {
                    left: x as u32,
                    top: y as u32,
                    front: 0,
                    right: (x + 6) as u32,
                    bottom: (y + 1) as u32,
                    back: 1,
                };
                self.context.CopySubresourceRegion(
                    &self.strips,
                    0,
                    dst,
                    0,
                    0,
                    &texture,
                    0,
                    Some(&area),
                );
            }
            self.context
                .Map(&self.strips, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .unwrap();
            let pixels = &*map.pData.cast::<[[u8; 4]; 12]>();
            let result = signature(pixels);
            self.context.Unmap(&self.strips, 0);
            result
        }
    }
}

fn signature(pixels: &[[u8; 4]; 12]) -> Focus {
    let bright = |p: &[u8; 4]| p[0] > 180 && p[1] > 160 && p[2] > 140;
    let dark = |p: &[u8; 4]| p[..3].iter().all(|&channel| channel < 110);
    let (a, b) = pixels.split_at(6);
    if a.iter().all(bright) && b.iter().all(dark) {
        Focus::Account
    } else if a.iter().all(dark) && b.iter().all(bright) {
        Focus::Collapse
    } else {
        Focus::Unknown
    }
}

#[test]
fn both_focus_outlines_must_switch_together() {
    let mut pixels = [[0; 4]; 12];
    assert_eq!(signature(&pixels), Focus::Unknown);
    pixels[..6].fill([255, 220, 197, 255]);
    assert_eq!(signature(&pixels), Focus::Account);
    pixels[6..].fill([255, 220, 197, 255]);
    assert_eq!(signature(&pixels), Focus::Unknown);
    pixels[..6].fill([24; 4]);
    assert_eq!(signature(&pixels), Focus::Collapse);
    pixels[11] = [24; 4];
    assert_eq!(signature(&pixels), Focus::Unknown);
}

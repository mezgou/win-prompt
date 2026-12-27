use std::panic::{AssertUnwindSafe, catch_unwind};

use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW,
    MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{SM_CXDRAG, SM_CYDRAG};
use windows::core::BOOL;

use crate::app::presentation::Anchor;

#[derive(Clone, Debug)]
pub(crate) struct Monitor {
    name: String,
    pub(crate) bounds: RECT,
    pub(crate) work: RECT,
    dpi: u32,
}

impl Monitor {
    fn read(handle: HMONITOR) -> Option<Self> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut dpi = 96;

        // SAFETY: MONITORINFOEXW begins with MONITORINFO. cbSize describes the
        // full writable object. Windows validates the transient monitor handle.
        unsafe {
            if !GetMonitorInfoW(handle, &mut info.monitorInfo).as_bool() {
                return None;
            }
            if GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut 0).is_err() {
                dpi = 96;
            }
        }

        let end = info.szDevice.iter().position(|&x| x == 0)?;
        Some(Self {
            name: String::from_utf16_lossy(&info.szDevice[..end]),
            bounds: info.monitorInfo.rcMonitor,
            work: info.monitorInfo.rcWork,
            dpi,
        })
    }

    pub(crate) fn at(point: POINT) -> Option<Self> {
        // SAFETY: Returns a borrowed display handle. No allocation or lifetime transfer.
        Self::read(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY) })
    }

    pub(crate) fn resolve(anchor: &Anchor) -> Option<Self> {
        if !anchor.monitor.is_empty() {
            let mut search = Search {
                name: &anchor.monitor,
                result: None,
            };
            // SAFETY: Enumeration is synchronous on this thread. search remains live
            // and exclusively available to the callback until EnumDisplayMonitors returns.
            unsafe {
                let _ = EnumDisplayMonitors(
                    None,
                    None,
                    Some(visit_monitor),
                    LPARAM(&mut search as *mut _ as isize),
                );
            }
            if search.result.is_some() {
                return search.result;
            }
        }
        Self::at(POINT::default())
    }

    pub(crate) fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    pub(crate) fn place(&self, anchor: &Anchor, width: f32, height: f32) -> RECT {
        let area = self.work;
        let scale = self.scale();
        let width = px(width, scale).clamp(1, (area.right - area.left).max(1));
        let height = px(height, scale).clamp(1, (area.bottom - area.top).max(1));
        let x = place_axis(area.left, area.right - width, anchor.right, anchor.x, scale);
        let y = place_axis(
            area.top,
            area.bottom - height,
            anchor.bottom,
            anchor.y,
            scale,
        );
        RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        }
    }
}

struct Search<'a> {
    name: &'a str,
    result: Option<Monitor>,
}

extern "system" fn visit_monitor(handle: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Only resolve supplies this pointer for the synchronous enumeration.
        let search = unsafe { &mut *(data.0 as *mut Search<'_>) };
        if let Some(monitor) = Monitor::read(handle)
            && monitor.name == search.name
        {
            search.result = Some(monitor);
            return false.into();
        }
        true.into()
    }))
    .unwrap_or(BOOL(0))
}

fn px(value: f32, scale: f32) -> i32 {
    (value * scale).round() as i32
}

fn place_axis(start: i32, end: i32, far: bool, offset: u32, scale: f32) -> i32 {
    let offset = px(offset as f32, scale).min((end - start).max(0));
    if far { end - offset } else { start + offset }
}

#[derive(Default)]
struct Snap {
    far: Option<bool>,
}

impl Snap {
    fn distance(&mut self, near: i32, far: i32, scale: f32) -> (bool, u32) {
        let side = far < near;
        let distance = near.min(far) as f32 / scale;
        let threshold = if self.far == Some(side) { 20.0 } else { 12.0 };
        self.far = (distance <= threshold).then_some(side);

        (
            side,
            if self.far.is_some() {
                12
            } else {
                distance.round() as u32
            },
        )
    }
}

pub(crate) struct Drag {
    origin: POINT,
    offset: (f32, f32),
    threshold: (i32, i32),
    horizontal: Snap,
    vertical: Snap,
    pub(crate) destination: Option<Anchor>,
}

impl Drag {
    pub(crate) fn begin(point: POINT, bounds: RECT, monitor: &Monitor) -> Self {
        // SAFETY: Both metrics are value queries using the current monitor's DPI.
        let threshold = unsafe {
            (
                GetSystemMetricsForDpi(SM_CXDRAG, monitor.dpi),
                GetSystemMetricsForDpi(SM_CYDRAG, monitor.dpi),
            )
        };
        let offset = (
            (point.x - bounds.left) as f32 / monitor.scale(),
            (point.y - bounds.top) as f32 / monitor.scale(),
        );

        Self {
            origin: point,
            offset,
            threshold,
            horizontal: Snap::default(),
            vertical: Snap::default(),
            destination: None,
        }
    }

    pub(crate) fn update(&mut self, point: POINT, monitor: &Monitor, size: (f32, f32)) {
        if self.destination.is_none()
            && (point.x - self.origin.x).abs() < self.threshold.0
            && (point.y - self.origin.y).abs() < self.threshold.1
        {
            return;
        }

        let scale = monitor.scale();
        let work = monitor.work;
        let left = point.x - px(self.offset.0, scale);
        let top = point.y - px(self.offset.1, scale);
        let (right, x) = self.horizontal.distance(
            left - work.left,
            work.right - left - px(size.0, scale),
            scale,
        );
        let (bottom, y) =
            self.vertical
                .distance(top - work.top, work.bottom - top - px(size.1, scale), scale);

        self.destination = Some(Anchor {
            monitor: monitor.name.clone(),
            right,
            bottom,
            x,
            y,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(dpi: u32) -> Monitor {
        let area = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        Monitor {
            name: "test".into(),
            bounds: area,
            work: area,
            dpi,
        }
    }

    #[test]
    fn both_forms_share_the_same_corner_at_all_test_scales() {
        for dpi in [96, 120, 144, 192] {
            let screen = monitor(dpi);
            let anchor = Anchor::default();

            let small = screen.place(&anchor, 368.0, 60.0);
            let large = screen.place(&anchor, 376.0, 400.0);

            assert_eq!(small.right, large.right);
            assert_eq!(small.bottom, large.bottom);
            assert_eq!(large.right - large.left, (376 * dpi / 96) as i32);
            assert_eq!(small.top - large.top, (340 * dpi / 96) as i32);
        }
    }

    #[test]
    fn fallback_clamps_without_changing_the_preference() {
        let anchor = Anchor {
            x: u32::MAX,
            y: 1200,
            ..Default::default()
        };

        let placed = monitor(192).place(&anchor, 500.0, 600.0);

        assert_eq!((placed.left, placed.top), (-1920, 0));
        assert_eq!(placed.bottom, 1040);
        assert_eq!(anchor.x, u32::MAX);
    }

    #[test]
    fn snap_uses_distinct_entry_and_release_thresholds() {
        let mut snap = Snap::default();

        assert_eq!(snap.distance(26, 500, 2.0), (false, 13));
        assert_eq!(snap.distance(20, 500, 2.0), (false, 12));
        assert_eq!(snap.distance(40, 500, 2.0), (false, 12));
        assert_eq!(snap.distance(42, 500, 2.0), (false, 21));
        assert_eq!(snap.distance(500, -30, 2.0), (true, 12));
    }
}

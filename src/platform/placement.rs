use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, DM_DISPLAYFREQUENCY, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors,
    EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFOEXW,
    MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{SM_CXDRAG, SM_CYDRAG};
use windows::core::{BOOL, HSTRING};

use crate::app::presentation::Anchor;

#[derive(Clone, Debug, PartialEq)]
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
        // A missing drag target must not silently become the primary display.
        // SAFETY: Returns a borrowed display handle. No allocation or lifetime transfer.
        let handle = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) };
        if handle.is_invalid() {
            return None;
        }
        Self::read(handle)
    }

    pub(crate) fn same_device(&self, other: &Self) -> bool {
        self.name == other.name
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

    pub(crate) fn frame_interval(&self) -> Duration {
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let name = HSTRING::from(self.name.as_str());
        // SAFETY: The monitor name and sized output live through the synchronous
        // query. No driver-specific storage is requested.
        let read = unsafe { EnumDisplaySettingsW(&name, ENUM_CURRENT_SETTINGS, &mut mode) };
        let hz = if read.as_bool()
            && mode.dmFields.contains(DM_DISPLAYFREQUENCY)
            && mode.dmDisplayFrequency > 1
        {
            mode.dmDisplayFrequency
        } else {
            // Some drivers report only the default mode, without a frequency.
            60
        };
        Duration::from_secs_f64(1.0 / f64::from(hz))
    }

    // Widget dimensions arrive in pixels. Desktop offsets always use monitor DPI alone.
    pub(crate) fn place(&self, anchor: &Anchor, (width, height): (i32, i32)) -> RECT {
        let area = self.work;
        let scale = self.scale();
        let width = width.clamp(1, (area.right - area.left).max(1));
        let height = height.clamp(1, (area.bottom - area.top).max(1));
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

// A swipe must not become a click on release, even on a surface that
// cannot move (outside the drag handle or with position locked).
#[derive(Clone, Copy)]
pub(crate) struct ClickArea {
    origin: POINT,
    threshold: (u32, u32),
}

impl ClickArea {
    pub(crate) fn new(origin: POINT, monitor: &Monitor) -> Self {
        // SAFETY: Both metrics are value queries using the current monitor's DPI.
        let threshold = unsafe {
            (
                GetSystemMetricsForDpi(SM_CXDRAG, monitor.dpi)
                    .unsigned_abs()
                    .max(1),
                GetSystemMetricsForDpi(SM_CYDRAG, monitor.dpi)
                    .unsigned_abs()
                    .max(1),
            )
        };
        Self { origin, threshold }
    }

    pub(crate) fn contains(self, point: POINT) -> bool {
        point.x.abs_diff(self.origin.x) < self.threshold.0
            && point.y.abs_diff(self.origin.y) < self.threshold.1
    }
}

pub(crate) struct Drag {
    pub(crate) click: ClickArea,
    offset: (f32, f32),
    horizontal: Snap,
    vertical: Snap,
    pub(crate) point: Option<POINT>,
    anchor: Anchor,
}

impl Drag {
    pub(crate) fn begin(point: POINT, bounds: RECT, monitor: &Monitor) -> Self {
        let offset = (
            (point.x - bounds.left) as f32 / monitor.scale(),
            (point.y - bounds.top) as f32 / monitor.scale(),
        );

        Self {
            click: ClickArea::new(point, monitor),
            offset,
            horizontal: Snap::default(),
            vertical: Snap::default(),
            point: None,
            anchor: Anchor::default(),
        }
    }

    pub(crate) fn update(&mut self, point: POINT) -> bool {
        if self.point.is_none() && self.click.contains(point) {
            return false;
        }

        self.point = Some(point);
        true
    }

    // Measure against the destination work area first. A DPI or layout change
    // can move the far edges without another mouse message.
    pub(crate) fn destination(&mut self, monitor: &Monitor, size: (i32, i32)) -> Option<&Anchor> {
        let point = self.point?;
        let scale = monitor.scale();
        let work = monitor.work;
        let left = point.x - px(self.offset.0, scale);
        let top = point.y - px(self.offset.1, scale);
        (self.anchor.right, self.anchor.x) =
            self.horizontal
                .distance(left - work.left, work.right - left - size.0, scale);
        (self.anchor.bottom, self.anchor.y) =
            self.vertical
                .distance(top - work.top, work.bottom - top - size.1, scale);

        self.anchor.monitor.clone_from(&monitor.name);
        Some(&self.anchor)
    }

    pub(crate) fn finish(mut self, monitor: &Monitor, size: (i32, i32)) -> Option<Anchor> {
        self.destination(monitor, size)?;
        Some(self.anchor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::presentation::pixel_size;
    use crate::app::{Preferences, WidgetScale};
    use crate::storage::settings;

    impl Monitor {
        pub(crate) fn with_dpi(mut self, dpi: u32) -> Self {
            self.dpi = dpi;
            self
        }
    }

    fn monitor(dpi: u32) -> Monitor {
        let area = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        Monitor {
            name: r"\\.\DISPLAY2".into(),
            bounds: RECT {
                bottom: 1080,
                ..area
            },
            work: area,
            dpi,
        }
    }

    fn primary() -> Monitor {
        let mut screen = monitor(96);
        screen.name = r"\\.\DISPLAY1".into();
        screen.bounds.left = 0;
        screen.bounds.right = 1920;
        screen.work = RECT {
            bottom: 1040,
            ..screen.bounds
        };
        screen
    }

    #[test]
    fn threshold_stays_crossed_after_returning_to_the_origin() {
        let screen = primary();
        let size = (368, 60);
        let bounds = screen.place(&Anchor::default(), size);
        let origin = POINT {
            x: bounds.left + 137,
            y: bounds.top + 21,
        };
        for (dx, dy) in [(-4, 0), (0, 6)] {
            let mut drag = Drag::begin(origin, bounds, &screen);
            drag.click.threshold = (4, 6);
            assert!(!drag.update(POINT {
                x: origin.x - 3,
                y: origin.y + 5
            }));
            assert!(drag.destination(&screen, size).is_none());
            assert!(drag.update(POINT {
                x: origin.x + dx,
                y: origin.y + dy
            }));
            assert!(drag.update(origin));
            let anchor = drag.destination(&screen, size).unwrap();
            assert_eq!(screen.place(anchor, size), bounds);
        }
    }

    #[test]
    fn cross_scale_drag_uses_the_final_layout_and_reopens_at_the_same_grip() {
        let source = primary();
        let bounds = source.place(&Anchor::default(), (368, 60));
        let origin = POINT {
            x: bounds.left + 137,
            y: bounds.top + 21,
        };
        let mut drag = Drag::begin(origin, bounds, &source);
        let mut target = monitor(144);
        assert!(drag.update(POINT { x: -630, y: 720 }));

        // A 137 x 21 DIP grip rounds to 206 x 32 px at 150%. The saved
        // integral DIP inset costs one additional pixel on the vertical axis.
        let size = pixel_size(368.0, 60.0, target.scale());
        let preview = drag.destination(&target, size).unwrap();
        assert!(preview.right && preview.bottom);
        assert_eq!((preview.x, preview.y), (189, 175));
        let placed = target.place(preview, size);
        assert_eq!((placed.left, placed.top), (-836, 687));

        // No further pointer motion. Reflow and a reserved work area change
        // both far edges, but the original logical grip stays at (-630, 720).
        target.dpi = 192;
        target.work.right = -80;
        target.work.bottom = 1000;
        let size = pixel_size(336.0, 84.0, target.scale());
        let anchor = drag.finish(&target, size).unwrap();
        assert_eq!(anchor.monitor, target.name);
        assert!(anchor.right && anchor.bottom);
        assert_eq!((anchor.x, anchor.y), (76, 77));
        let prefs = Preferences {
            anchor,
            ..Default::default()
        };
        let saved = settings::encode(&prefs).unwrap();
        let reopened = settings::decode(&saved).unwrap();
        assert_eq!(reopened, prefs);
        let placed = target.place(&reopened.anchor, size);
        assert_eq!((placed.left + 274, placed.top + 42), (-630, 720));
        assert_eq!((placed.right, placed.bottom), (-232, 846));
    }

    #[test]
    fn expanded_drag_scales_a_fractional_grip_back_to_the_primary_and_snaps() {
        let source = monitor(192);
        let bounds = source.place(&Anchor::default(), pixel_size(376.0, 400.0, source.scale()));
        let origin = POINT {
            x: bounds.left + 403,
            y: bounds.top + 65,
        };
        let mut drag = Drag::begin(origin, bounds, &source);
        let target = primary();
        let size = (376, 400);

        assert!(drag.update(POINT { x: 610, y: 337 }));
        let anchor = drag.destination(&target, size).unwrap();
        assert_eq!(anchor.monitor, target.name);
        assert!(!anchor.right && !anchor.bottom);
        assert_eq!((anchor.x, anchor.y), (408, 304));

        // The pointer is over the taskbar. Keep the whole card in the work area.
        assert!(drag.update(POINT { x: 1, y: 1060 }));
        let anchor = drag.destination(&target, size).unwrap();
        assert!(!anchor.right && anchor.bottom);
        let placed = target.place(anchor, size);
        assert_eq!((placed.left, placed.bottom), (12, 1028));
    }

    #[test]
    fn both_forms_share_the_same_corner_at_all_test_scales() {
        for dpi in [96, 120, 144, 192] {
            let screen = monitor(dpi);
            let anchor = Anchor::default();

            let small = screen.place(&anchor, pixel_size(368.0, 60.0, screen.scale()));
            let large = screen.place(&anchor, pixel_size(376.0, 400.0, screen.scale()));

            assert_eq!(small.right, large.right);
            assert_eq!(small.bottom, large.bottom);
            assert_eq!(large.right - large.left, (376 * dpi / 96) as i32);
            assert_eq!(small.top - large.top, (340 * dpi / 96) as i32);
        }
    }

    #[test]
    fn widget_resizing_preserves_the_monitor_inset_and_round_trips_without_drift() {
        use WidgetScale::{Percent80, Percent100, Percent120};

        for (dpi, widths) in [
            (96, [301, 376, 451]),
            (120, [376, 470, 564]),
            (144, [451, 564, 677]),
            (192, [602, 752, 902]),
        ] {
            let screen = monitor(dpi);
            for far in [false, true] {
                let anchor = Anchor {
                    right: far,
                    bottom: !far,
                    ..Default::default()
                };
                let place = |w, h, choice: WidgetScale| {
                    screen.place(&anchor, pixel_size(w, h, screen.scale() * choice.factor()))
                };
                let original = place(376.0, 400.0, Percent100);
                let inset = (dpi / 4) as i32;
                for (choice, width) in [Percent80, Percent100, Percent120].into_iter().zip(widths) {
                    let card = place(376.0, 400.0, choice);
                    assert_eq!(card.right - card.left, width);
                    for bounds in [card, place(368.0, 60.0, choice)] {
                        if far {
                            assert_eq!(screen.work.right - bounds.right, inset);
                            assert_eq!(bounds.top - screen.work.top, inset);
                        } else {
                            assert_eq!(bounds.left - screen.work.left, inset);
                            assert_eq!(screen.work.bottom - bounds.bottom, inset);
                        }
                    }
                }
                assert_eq!(place(376.0, 400.0, Percent100), original);
            }
        }
    }

    #[test]
    fn scaled_drag_snaps_the_rendered_edge_in_destination_monitor_units() {
        let source = primary();
        let target = monitor(120);
        for choice in [WidgetScale::Percent80, WidgetScale::Percent120] {
            let bounds = source.place(&Anchor::default(), pixel_size(368.0, 60.0, choice.factor()));
            let mut drag = Drag::begin(
                POINT {
                    x: bounds.left + 80,
                    y: bounds.top + 20,
                },
                bounds,
                &source,
            );
            let size = pixel_size(368.0, 60.0, target.scale() * choice.factor());
            // Grip is 100 x 25 physical pixels at 125% DPI. The 12/20 DIP
            // thresholds are 15/25 pixels at either widget size.
            for (gap, inset) in [(16, 13), (15, 12), (25, 12), (26, 21)] {
                let point = POINT {
                    x: target.work.right - size.0 - gap + 100,
                    y: 125,
                };
                assert!(drag.update(point));
                let anchor = drag.destination(&target, size).unwrap();
                assert!(anchor.right && !anchor.bottom);
                assert_eq!((anchor.x, anchor.y), (inset, 80));
                let placed = target.place(anchor, size);
                assert_eq!(placed.top + 25, point.y);
                assert_eq!(
                    placed.right,
                    target.work.right - px(inset as f32, target.scale())
                );
            }
        }
    }

    #[test]
    fn fallback_clamps_without_changing_the_preference() {
        let anchor = Anchor {
            monitor: primary().name,
            x: u32::MAX,
            y: 1200,
            ..Default::default()
        };

        let fallback = monitor(192);
        for (width, height) in [(368.0, 60.0), (376.0, 400.0), (500.0, 600.0)] {
            let placed = fallback.place(&anchor, pixel_size(width, height, fallback.scale()));
            assert_eq!((placed.left, placed.top), (-1920, 0));
            assert_eq!(placed.right, -1920 + (width * 2.0) as i32);
            assert_eq!(placed.bottom, ((height * 2.0) as i32).min(1040));
        }
        assert_eq!(anchor.monitor, primary().name);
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

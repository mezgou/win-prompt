//! Connect a content-bearing desktop update to one completed presentation on that output.

use std::mem::size_of;
use std::time::Duration;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
    QueryDisplayConfig,
};
use windows::Win32::Graphics::DirectComposition::{
    COMPOSITION_FRAME_ID_COMPLETED, COMPOSITION_FRAME_ID_CREATED, COMPOSITION_FRAME_STATS,
    COMPOSITION_TARGET_ID, DCompositionGetFrameId, DCompositionGetStatistics,
    DCompositionGetTargetStatistics, DCompositionWaitForCompositorClock,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use super::{Pending, Rejected};

pub(super) fn now() -> u64 {
    let mut time = 0;
    // SAFETY: QPC writes one counter to the live local output.
    unsafe { QueryPerformanceCounter(&mut time) }.unwrap();
    time.try_into().unwrap()
}

pub(super) fn frequency() -> u64 {
    let mut hz = 0;
    // SAFETY: Windows writes the machine's counter frequency to one live i64.
    unsafe { QueryPerformanceFrequency(&mut hz) }.unwrap();
    hz.try_into().unwrap()
}

pub(super) struct Target(DISPLAYCONFIG_PATH_INFO);

impl Target {
    pub(super) fn from_output(name: [u16; 32]) -> Self {
        let flags = QDC_ONLY_ACTIVE_PATHS;
        let (mut n, mut m) = (0, 0);
        // SAFETY: Both counts describe the vectors passed to the synchronous query.
        // A topology change fails the trial rather than reusing a stale mapping.
        let paths = unsafe {
            GetDisplayConfigBufferSizes(flags, &mut n, &mut m)
                .ok()
                .unwrap();
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
            QueryDisplayConfig(
                flags,
                &mut n,
                paths.as_mut_ptr(),
                &mut m,
                modes.as_mut_ptr(),
                None,
            )
            .ok()
            .unwrap();
            paths.truncate(n as usize);
            paths
        };
        let mut matches = paths.into_iter().filter(|path| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: header is the first field of the requested, fully sized output.
            assert_eq!(unsafe { DisplayConfigGetDeviceInfo(&mut source.header) }, 0);
            source.viewGdiDeviceName == name
        });
        let path = matches.next().expect("missing active output");
        assert!(matches.next().is_none(), "duplicated display");
        let rate = path.targetInfo.refreshRate;
        assert!(rate.Numerator > 0 && rate.Denominator > 0);
        println!("refresh_hz={}/{}", rate.Numerator, rate.Denominator);
        Self(path)
    }

    pub(super) fn period(&self) -> Duration {
        let rate = self.0.targetInfo.refreshRate;
        Duration::from_secs_f64(f64::from(rate.Denominator) / f64::from(rate.Numerator))
    }

    fn matches(&self, id: &COMPOSITION_TARGET_ID) -> bool {
        id.displayAdapterLuid == self.0.targetInfo.adapterId
            && id.vidPnSourceId == self.0.sourceInfo.id
            && id.vidPnTargetId == self.0.targetInfo.id
    }

    pub(super) fn completed() -> u64 {
        // SAFETY: Read a scalar snapshot of the compositor clock, with no borrowed handles.
        unsafe { DCompositionGetFrameId(COMPOSITION_FRAME_ID_COMPLETED) }.unwrap()
    }

    pub(super) fn created() -> u64 {
        // SAFETY: Query a scalar upper bound after acquiring the changed desktop image.
        unsafe { DCompositionGetFrameId(COMPOSITION_FRAME_ID_CREATED) }.unwrap()
    }

    /// Pace inputs without treating a compositor wake as evidence of display.
    pub(super) fn pace() {
        for _ in 0..3 {
            // SAFETY: No handles are supplied. Each wait has a finite timeout.
            assert_eq!(unsafe { DCompositionWaitForCompositorClock(None, 100) }, 0);
        }
    }

    pub(super) fn displayed(&self, input: &Pending) -> Result<Presentation, Rejected> {
        let frames = self
            .history(input.before, input.end)
            .ok_or(Rejected::Statistics)?;
        let frame = correlate(
            &frames,
            input.previous,
            input.update,
            input.draw,
            frequency() / 1000,
        )?;
        if frame.displayed > input.until {
            return Err(Rejected::Late);
        }
        Ok(frame)
    }

    fn history(&self, before: u64, end: u64) -> Option<Vec<Presentation>> {
        if end <= before || end - before > 128 || end > Self::completed() {
            return None;
        }

        let mut presentations = Vec::new();
        for id in before + 1..=end {
            let mut stats = COMPOSITION_FRAME_STATS::default();
            let mut targets = [COMPOSITION_TARGET_ID::default(); 16];
            let mut count = 0;
            // SAFETY: Both output buffers survive the call. Reject truncated target lists.
            unsafe {
                DCompositionGetStatistics(
                    id,
                    &mut stats,
                    targets.len() as u32,
                    Some(targets.as_mut_ptr()),
                    Some(&mut count),
                )
            }
            .ok()?;
            for target in targets
                .get(..count as usize)?
                .iter()
                .filter(|t| self.matches(t))
            {
                // SAFETY: Use the target returned for this exact compositor frame.
                let t = unsafe { DCompositionGetTargetStatistics(id, target) }.ok()?;
                if t.presentTime != 0 {
                    presentations.push(Presentation {
                        start: stats.startTime,
                        present: t.presentTime,
                        displayed: t.completedStats.time,
                        submitted: t.presentedStats.presentCount,
                        completed: t.completedStats.presentCount,
                    });
                }
            }
        }
        Some(presentations)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Presentation {
    pub(super) start: u64,
    pub(super) present: u64,
    pub(super) displayed: u64,
    submitted: u32,
    completed: u32,
}

fn correlate(
    frames: &[Presentation],
    previous: u64,
    update: u64,
    draw: u64,
    limit: u64,
) -> Result<Presentation, Rejected> {
    // Reject competing presents since the last unchanged image before applying
    // the skew bound. A closer timestamp cannot resolve an ambiguous interval.
    let mut candidates = frames
        .iter()
        .filter(|f| f.present > previous && f.present <= update);
    let frame = *candidates.next().ok_or(Rejected::NoPresent)?;
    if candidates.next().is_some() {
        return Err(Rejected::Competing);
    }
    if update - frame.present > limit {
        return Err(Rejected::Skew);
    }
    if draw == 0 || draw > frame.start || frame.start > frame.present {
        return Err(Rejected::Ordering);
    }
    if frame.submitted == 0 || frame.completed != frame.submitted || frame.displayed < update {
        return Err(Rejected::Incomplete);
    }
    Ok(frame)
}

#[test]
fn desktop_update_requires_one_completed_present_after_the_draw() {
    use Rejected::*;
    let frame = Presentation {
        start: 20,
        present: 25,
        displayed: 35,
        submitted: 8,
        completed: 8,
    };
    let join = |frames: &[Presentation]| correlate(frames, 17, 27, 15, 3);
    assert_eq!(join(&[frame]), Ok(frame));
    assert_eq!(join(&[]), Err(NoPresent));
    // The earlier present is outside the skew bound but still competes for this update.
    let earlier = Presentation {
        present: 21,
        ..frame
    };
    assert_eq!(join(&[earlier, frame]), Err(Competing));
    assert_eq!(correlate(&[earlier, frame], 22, 27, 15, 3), Ok(frame));
    assert_eq!(join(&[earlier]), Err(Skew));
    assert_eq!(join(&[Presentation { start: 14, ..frame }]), Err(Ordering));
    assert_eq!(
        join(&[Presentation {
            present: 28,
            ..frame
        }]),
        Err(NoPresent)
    );
    assert_eq!(
        join(&[Presentation {
            completed: 9,
            ..frame
        }]),
        Err(Incomplete)
    );
    assert_eq!(
        join(&[Presentation {
            displayed: 26,
            ..frame
        }]),
        Err(Incomplete)
    );
}

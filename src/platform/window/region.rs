//! Win32 hit testing is binary. Keep every pixel the rounded Composition clip
//! can cover, including the last fraction of a pixel along each tangent.

use windows::Win32::Foundation::{E_INVALIDARG, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, ExtCreateRegion, HRGN, RDH_RECTANGLES, RGNDATA, RGNDATAHEADER, SetWindowRgn,
};
use windows::core::{Error, Result};

use crate::app::presentation::Outline;

pub(crate) fn apply(hwnd: HWND, width: i32, height: i32, radius: f32) -> Result<()> {
    let region = create(Outline::new((width, height), radius))?;
    // SAFETY: The STA owns this live HWND. Windows takes ownership of the
    // newly created region only on successful installation.
    unsafe {
        if SetWindowRgn(hwnd, Some(region), false) == 0 {
            let error = Error::from_thread();
            let _ = DeleteObject(region.into());
            return Err(error);
        }
    }
    Ok(())
}

fn create(outline: Outline) -> Result<HRGN> {
    let Outline { width, height, .. } = outline;
    let bounds = RECT {
        right: width,
        bottom: height,
        ..Default::default()
    };
    let cap = (outline.radius.ceil() as usize).saturating_sub(1);
    let count = 2 * cap + 1;

    // RGNDATA is a header followed immediately by sorted, nonoverlapping RECTs.
    // Reserve the header in the same aligned allocation as the scanlines.
    const HEADER: usize = size_of::<RGNDATAHEADER>() / size_of::<RECT>();
    const {
        assert!(size_of::<[RECT; HEADER]>() == size_of::<RGNDATAHEADER>());
        assert!(align_of::<RECT>() >= align_of::<RGNDATA>());
    }
    let bytes = u32::try_from((HEADER + count) * size_of::<RECT>()).map_err(|_| E_INVALIDARG)?;
    let mut data = vec![bounds; HEADER + count];
    let rows = &mut data[HEADER..];
    for y in 0..cap {
        let inset = outline.inset(y as i32);
        let row = RECT {
            left: inset,
            top: y as i32,
            right: width - inset,
            bottom: y as i32 + 1,
        };
        rows[y] = row;
        rows[count - 1 - y] = RECT {
            top: height - row.bottom,
            bottom: height - row.top,
            ..row
        };
    }
    rows[cap].top = cap as i32;
    rows[cap].bottom = height - cap as i32;

    let header = RGNDATAHEADER {
        dwSize: size_of::<RGNDATAHEADER>() as u32,
        iType: RDH_RECTANGLES,
        nCount: count as u32,
        nRgnSize: bytes - size_of::<RGNDATAHEADER>() as u32,
        rcBound: bounds,
    };
    // SAFETY: The first HEADER slots fit the aligned header. ExtCreateRegion
    // copies the complete buffer synchronously and returns an owned region.
    unsafe {
        data.as_mut_ptr().cast::<RGNDATAHEADER>().write(header);
        let region = ExtCreateRegion(None, bytes, data.as_ptr().cast());
        if region.is_invalid() {
            return Err(Error::from_thread());
        }
        Ok(region)
    }
}

#[test]
fn region_preserves_partial_coverage_and_passes_through_empty_pixels() -> Result<()> {
    use std::mem::DropGuard;

    use windows::Win32::Graphics::Gdi::PtInRegion;

    // A pixel intersects the arc iff its nearest point is strictly inside
    // the circle. Check all four corners, both joins and a mid-resize shape.
    for (width, height, radius) in [
        (376, 400, 36.0),
        (368, 60, 30.0),
        (470, 500, 45.0),
        (460, 75, 37.5),
        (375, 369, 35.446667),
    ] {
        let outline = Outline::new((width, height), radius);
        let region = DropGuard::new(create(outline)?, |handle| {
            // SAFETY: The test never transfers this owned region to Windows.
            let _ = unsafe { DeleteObject(handle.into()) };
        });
        let r = f64::from(radius);
        let distance = |n: i32| (r - f64::from(n + 1)).max(0.0);
        for i in 0..=r.ceil() as i32 {
            for j in 0..=r.ceil() as i32 {
                let expected = distance(i).hypot(distance(j)) < r;
                for x in [i, width - i - 1] {
                    for y in [j, height - j - 1] {
                        // SAFETY: The region stays live throughout this query.
                        let inside = unsafe { PtInRegion(*region, x, y).as_bool() };
                        assert_eq!(inside, expected, "{outline:?} at {x},{y}");
                        assert_eq!(outline.contains(x, y), inside);
                    }
                }
            }
        }
    }
    Ok(())
}

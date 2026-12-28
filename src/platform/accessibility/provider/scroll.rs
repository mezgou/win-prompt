//! Reach clipped rows on small work areas without simulating keyboard or wheel input.

use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::UI::Accessibility::{
    IScrollItemProvider_Impl, IScrollProvider_Impl, ScrollAmount,
    ScrollAmount_LargeDecrement as LARGE_DECREMENT, ScrollAmount_LargeIncrement as LARGE_INCREMENT,
    ScrollAmount_NoAmount as NONE, ScrollAmount_SmallDecrement as SMALL_DECREMENT,
    ScrollAmount_SmallIncrement as SMALL_INCREMENT, UIA_ScrollPatternNoScroll,
};
use windows_core::{BOOL, Error, Result};

use super::{Action, Child_Impl, Root_Impl, Viewport, invalid};

impl Viewport {
    pub(in crate::platform::accessibility) fn percent(self) -> f64 {
        100.0 * f64::from(self.offset) / f64::from(self.range)
    }

    pub(in crate::platform::accessibility) fn view_size(self) -> f64 {
        100.0 * f64::from(self.height) / f64::from(self.height + self.range)
    }
}

impl IScrollProvider_Impl for Root_Impl {
    fn Scroll(&self, horizontal: ScrollAmount, vertical: ScrollAmount) -> Result<()> {
        self.element.call(|bridge, view, _| {
            let viewport = view.viewport.ok_or_else(invalid)?;
            if horizontal != NONE {
                return Err(invalid());
            }

            // Match Page Up/Down and arrow-key increments, including the overlap.
            let page = (viewport.height - 22.0).max(16.0);
            let amount = match vertical {
                LARGE_DECREMENT => -page,
                LARGE_INCREMENT => page,
                SMALL_DECREMENT => -32.0,
                SMALL_INCREMENT => 32.0,
                NONE => return Ok(()),
                _ => return Err(Error::from_hresult(E_INVALIDARG)),
            };
            bridge.post(view, None, Action::ScrollBy(amount))
        })
    }

    fn SetScrollPercent(&self, horizontal: f64, vertical: f64) -> Result<()> {
        self.element.call(|bridge, view, _| {
            let viewport = view.viewport.ok_or_else(invalid)?;
            if horizontal != UIA_ScrollPatternNoScroll {
                return Err(invalid());
            }
            if vertical == UIA_ScrollPatternNoScroll {
                return Ok(());
            }
            if !(0.0..=100.0).contains(&vertical) {
                return Err(Error::from_hresult(E_INVALIDARG));
            }

            let offset = (f64::from(viewport.range) * vertical / 100.0) as f32;
            bridge.post(view, None, Action::ScrollTo(offset))
        })
    }

    fn HorizontalScrollPercent(&self) -> Result<f64> {
        Ok(UIA_ScrollPatternNoScroll)
    }

    fn VerticalScrollPercent(&self) -> Result<f64> {
        self.element.call(|_, view, _| {
            Ok(view
                .viewport
                .map_or(UIA_ScrollPatternNoScroll, Viewport::percent))
        })
    }

    fn HorizontalViewSize(&self) -> Result<f64> {
        Ok(100.0)
    }

    fn VerticalViewSize(&self) -> Result<f64> {
        self.element
            .call(|_, view, _| Ok(view.viewport.map_or(100.0, Viewport::view_size)))
    }

    fn HorizontallyScrollable(&self) -> Result<BOOL> {
        Ok(false.into())
    }

    fn VerticallyScrollable(&self) -> Result<BOOL> {
        self.element
            .call(|_, view, _| Ok(view.viewport.is_some().into()))
    }
}

impl IScrollItemProvider_Impl for Child_Impl {
    fn ScrollIntoView(&self) -> Result<()> {
        self.element.call(|bridge, view, entry| {
            let item = &entry.ok_or_else(invalid)?.item;
            if view
                .viewport
                .is_some_and(|viewport| viewport.offset != item.reveal)
            {
                bridge.post(view, entry, Action::ScrollTo(item.reveal))?;
            }
            Ok(())
        })
    }
}

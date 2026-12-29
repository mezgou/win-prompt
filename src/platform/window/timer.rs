//! A single relative one-shot, borrowed only while the UI waits for a frame.

use std::cell::OnceCell;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW,
    SYNCHRONIZATION_SYNCHRONIZE, SetWaitableTimer, TIMER_MODIFY_STATE,
};
use windows::core::PCWSTR;

#[derive(Default)]
pub(super) struct FrameTimer(OnceCell<Option<OwnedHandle>>);

fn create() -> Option<OwnedHandle> {
    // SAFETY: Create an unnamed, non-inheritable timer on the UI thread.
    // Transfer the only successful handle directly to its owner.
    unsafe {
        let timer = CreateWaitableTimerExW(
            None,
            PCWSTR::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            (SYNCHRONIZATION_SYNCHRONIZE | TIMER_MODIFY_STATE).0,
        )
        .ok()?;
        Some(OwnedHandle::from_raw_handle(timer.0))
    }
}

impl FrameTimer {
    pub(super) fn arm(&self, delay: Duration) -> Option<Armed<'_>> {
        if delay.is_zero() {
            return None;
        }
        let due = -i64::try_from(delay.as_nanos().div_ceil(100)).ok()?;
        let timer = self.0.get_or_init(create).as_ref()?;
        // SAFETY: Windows copies the relative due time in 100 ns units.
        // No callback, periodic interval or wake from sleep is requested.
        unsafe {
            SetWaitableTimer(HANDLE(timer.as_raw_handle()), &due, 0, None, None, false).ok()?;
        }
        Some(Armed(timer.as_handle()))
    }
}

pub(super) struct Armed<'a>(BorrowedHandle<'a>);

impl Armed<'_> {
    pub(super) fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

impl Drop for Armed<'_> {
    fn drop(&mut self) {
        // SAFETY: The UI still owns this timer. A message or a worker can
        // interrupt the wait and cancel the animation before the deadline.
        let _ = unsafe { CancelWaitableTimer(self.raw()) };
    }
}

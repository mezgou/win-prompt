//! Auto-reset events have exactly one waiter. A wake is a hint to drain a queue.

use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};

pub(crate) struct Signal(OwnedHandle);

impl Signal {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: Create an unnamed, non-inheritable event. Transfer its unique
        // successful handle to OwnedHandle immediately.
        unsafe {
            let handle = CreateEventW(None, false, false, None)?;
            Ok(Self(OwnedHandle::from_raw_handle(handle.0)))
        }
    }

    pub(super) fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    /// Return true when the history watch needs draining. Check settings on
    /// every wake, even if a command or a history append arrived concurrently.
    pub(crate) fn wait(
        &self,
        history: Option<BorrowedHandle<'_>>,
        settings: Option<BorrowedHandle<'_>>,
        timeout: Option<Duration>,
    ) -> io::Result<bool> {
        let mut handles = [self.raw(), HANDLE::default(), HANDLE::default()];
        let mut length = 1;
        for watch in [settings, history].into_iter().flatten() {
            handles[length] = HANDLE(watch.as_raw_handle());
            length += 1;
        }

        // SAFETY: Each handle is a live event borrowed across this single wait.
        let result = unsafe { WaitForMultipleObjects(&handles[..length], false, millis(timeout)) };
        let index = result.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if result == WAIT_TIMEOUT {
            Ok(false)
        } else if index < length {
            Ok(history.is_some() && index == length - 1)
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(crate) fn notify(&self) {
        // SAFETY: The event was created with EVENT_MODIFY_STATE and remains
        // owned throughout the call. Failure would violate the handle invariant.
        unsafe { SetEvent(self.raw()) }.expect("a live WinPrompt event must be signalable");
    }
}

pub(super) fn millis(timeout: Option<Duration>) -> u32 {
    timeout.map_or(u32::MAX, |duration| {
        duration
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(u32::MAX - 1)) as u32
    })
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsHandle;

    use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::WaitForSingleObject;

    use super::*;

    #[test]
    fn only_the_absence_of_a_deadline_means_infinite() {
        assert_eq!(millis(None), u32::MAX);
        assert_eq!(millis(Some(Duration::MAX)), u32::MAX - 1);
        assert_eq!(millis(Some(Duration::ZERO)), 0);
        assert_eq!(millis(Some(Duration::from_nanos(1))), 1);
    }

    #[test]
    fn commands_and_settings_take_priority_over_history_notifications() {
        let commands = Signal::new().unwrap();
        let settings = Signal::new().unwrap();
        let history = Signal::new().unwrap();
        let wait = || {
            commands
                .wait(
                    Some(history.0.as_handle()),
                    Some(settings.0.as_handle()),
                    Some(Duration::ZERO),
                )
                .unwrap()
        };

        history.notify();
        settings.notify();
        commands.notify();
        assert!(!wait());
        assert!(!wait());
        assert!(wait());
        assert!(!wait());

        settings.notify();
        assert!(
            !commands
                .wait(None, Some(settings.0.as_handle()), Some(Duration::ZERO))
                .unwrap()
        );
        history.notify();
        assert!(
            commands
                .wait(Some(history.0.as_handle()), None, Some(Duration::ZERO))
                .unwrap()
        );
    }

    #[test]
    fn duplicate_wakes_coalesce_and_reset_after_a_single_wait() {
        let signal = Signal::new().unwrap();
        signal.notify();
        signal.notify();

        // SAFETY: Both nonblocking waits borrow this test's live event.
        unsafe {
            assert_eq!(WaitForSingleObject(signal.raw(), 0), WAIT_OBJECT_0);
            assert_eq!(WaitForSingleObject(signal.raw(), 0), WAIT_TIMEOUT);
        }
    }
}

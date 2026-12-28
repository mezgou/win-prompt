//! Connection and lock notifications are independent. In particular, reconnecting
//! to a locked session must never reveal the widget or resume background work.

use std::mem::DropGuard;

use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSActive, WTSFreeMemory,
    WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
};
use windows::Win32::UI::WindowsAndMessaging::{
    WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT,
    WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::PWSTR;

#[derive(Clone, Copy)]
pub(crate) enum Change {
    Connected(bool),
    Locked(bool),
}

impl Change {
    pub(super) fn from_message(code: u32) -> Option<Self> {
        match code {
            WTS_SESSION_LOCK => Some(Self::Locked(true)),
            WTS_SESSION_UNLOCK => Some(Self::Locked(false)),
            WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => Some(Self::Connected(false)),
            WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => Some(Self::Connected(true)),
            _ => None,
        }
    }

    pub(super) fn interrupts(self) -> bool {
        matches!(self, Self::Locked(true) | Self::Connected(false))
    }
}

#[derive(Default)]
pub(crate) struct Session {
    connected: Option<bool>,
    locked: Option<bool>,
}

impl Session {
    pub(crate) fn read() -> Self {
        query().unwrap_or_default()
    }

    pub(crate) fn blocked(&self) -> bool {
        self.locked != Some(false) || self.connected != Some(true)
    }

    pub(crate) fn change(&mut self, change: Change) {
        match change {
            Change::Connected(value) => self.connected = Some(value),
            Change::Locked(value) => self.locked = Some(value),
        }
        if !change.interrupts() {
            self.resolve_unknown();
        }
    }

    /// Retry an unavailable launch observation on explicit recovery only.
    /// Never replace a known lock or disconnection with a cached reading.
    pub(crate) fn resolve_unknown(&mut self) {
        if (self.connected.is_none() || self.locked.is_none())
            && let Some(observed) = query()
        {
            self.connected = self.connected.or(observed.connected);
            self.locked = self.locked.or(observed.locked);
        }
    }
}

fn query() -> Option<Session> {
    let mut buffer = PWSTR::null();
    let mut bytes = 0;
    // SAFETY: Both out parameters are live for the local WTS query. Success
    // transfers the buffer to us. Release it once, even on a bad size or level.
    unsafe {
        WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        )
        .ok()?;
        if buffer.is_null() {
            return None;
        }
        let buffer = DropGuard::new(buffer, |ptr| WTSFreeMemory(ptr.0.cast()));
        if (bytes as usize) < size_of::<WTSINFOEXW>() {
            return None;
        }
        let info = &*buffer.0.cast::<WTSINFOEXW>();
        if info.Level != 1 {
            return None;
        }

        // Level 1 selects this union member. Retain only the two status fields.
        let fields = &info.Data.WTSInfoExLevel1;
        Some(Session {
            connected: Some(fields.SessionState == WTSActive),
            locked: match fields.SessionFlags as u32 {
                WTS_SESSIONSTATE_LOCK => Some(true),
                WTS_SESSIONSTATE_UNLOCK => Some(false),
                _ => None,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_launch_evidence_keeps_sources_paused() {
        assert!(Session::default().blocked());
        for (connected, locked) in [(true, None), (false, Some(false)), (true, Some(true))] {
            assert!(
                Session {
                    connected: Some(connected),
                    locked
                }
                .blocked()
            );
        }
    }

    #[test]
    #[ignore = "requires an active, unlocked Windows session"]
    fn local_session_reports_an_unlocked_desktop() {
        assert!(!Session::read().blocked());
    }
}

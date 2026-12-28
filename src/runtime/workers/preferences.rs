//! A settings read starts a new observation. No notification or preview can
//! authorize a source. Every mutation checks the file behind the decision.

use std::os::windows::io::BorrowedHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use super::{Binding, Directory, Preferences, ReadError, settings};
use crate::app::preferences::SavedAccess;
use crate::platform::local::{SettingsFile, SettingsStamp};
use crate::platform::watch::SettingsWatch;

pub(super) struct Changed;

/// One local worker publishes durable permission. The UI can reserve only
/// the same binding and generation. Neither side holds the lock during I/O.
#[derive(Default)]
pub(super) struct AccountAccess(Mutex<Option<Grant>>);

struct Grant {
    generation: u64,
    binding: Binding,
    cancel: Weak<AtomicBool>,
}

impl AccountAccess {
    pub(super) fn set(&self, next: Option<(u64, Binding)>) {
        let mut current = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if current.as_ref().map(|g| (g.generation, g.binding)) == next {
            return;
        }

        if let Some(flag) = current.as_ref().and_then(|grant| grant.cancel.upgrade()) {
            flag.store(true, Ordering::Release);
        }
        *current = next.map(|(generation, binding)| Grant {
            generation,
            binding,
            cancel: Weak::new(),
        });
    }

    pub(super) fn reserve(&self, generation: u64, binding: Binding) -> Option<Arc<AtomicBool>> {
        let mut current = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let grant = current.as_mut()?;
        if grant.generation != generation || grant.binding != binding {
            return None;
        }

        let flag = Arc::new(AtomicBool::new(false));
        grant.cancel = Arc::downgrade(&flag);
        Some(flag)
    }
}

enum Phase {
    Active,
    Preview,
    Recovery,
}

struct Revision {
    stamp: SettingsStamp,
    watch: SettingsWatch,
    phase: Phase,
}

#[derive(Default)]
pub(super) struct Settings(Option<Revision>);

pub(super) fn decode(file: &SettingsFile) -> Result<Preferences, ReadError> {
    match file.contents() {
        Ok(Some(bytes)) => settings::decode(bytes),
        Ok(None) => Ok(Preferences::default()),
        Err(_) => Err(ReadError::Invalid),
    }
}

impl Settings {
    pub(super) fn handle(&self) -> Option<BorrowedHandle<'_>> {
        self.0.as_ref().map(|revision| revision.watch.handle())
    }

    pub(super) fn observe(&mut self, directory: &Directory) -> Result<(), Changed> {
        if let Some(current) = &mut self.0
            && current.watch.changed().map_err(|_| Changed)?
        {
            directory
                .check_settings(current.stamp)
                .map_err(|_| Changed)?;
        }
        Ok(())
    }

    fn load(&mut self, directory: &Directory, phase: Phase) -> Result<Preferences, ReadError> {
        // Arm before reading, even on first run. A missed creation could
        // otherwise turn a first save into a replacement.
        self.0 = None;
        let watch = SettingsWatch::start(directory).map_err(|_| ReadError::Unreadable)?;
        let file = directory.settings().map_err(|_| ReadError::Unreadable)?;
        let result = decode(&file);

        self.0 = Some(Revision {
            stamp: file.stamp,
            watch,
            phase: if result.is_ok() {
                phase
            } else {
                Phase::Recovery
            },
        });
        result
    }

    pub(super) fn read(&mut self, directory: &Directory) -> Result<Preferences, ReadError> {
        self.load(directory, Phase::Active)
    }

    pub(super) fn review(&mut self, directory: &Directory) -> Result<SavedAccess, ReadError> {
        let prefs = self.load(directory, Phase::Preview)?;
        if self
            .0
            .as_ref()
            .is_some_and(|r| r.stamp == SettingsStamp::Missing)
        {
            return Ok(SavedAccess::Missing);
        }
        Ok((&prefs).into())
    }

    pub(super) fn apply(&mut self, directory: &Directory) -> Result<Preferences, Changed> {
        let current = self.0.as_mut().ok_or(Changed)?;
        if !matches!(current.phase, Phase::Preview) {
            return Err(Changed);
        }

        let file = directory
            .check_settings(current.stamp)
            .map_err(|_| Changed)?;
        let prefs = decode(&file).map_err(|_| Changed)?;
        current.phase = Phase::Active;
        Ok(prefs)
    }

    /// Keep the checked handle alive through operations such as index removal.
    pub(super) fn active(&self, directory: &Directory) -> Result<SettingsFile, Changed> {
        let current = self.0.as_ref().ok_or(Changed)?;
        if !matches!(current.phase, Phase::Active) {
            return Err(Changed);
        }
        directory.check_settings(current.stamp).map_err(|_| Changed)
    }

    pub(super) fn save(
        &mut self,
        directory: &Directory,
        prefs: &Preferences,
    ) -> Result<bool, Changed> {
        let current = self.0.as_mut().ok_or(Changed)?;
        match current.phase {
            Phase::Preview => return Err(Changed),
            Phase::Recovery if prefs != &Preferences::default() => return Err(Changed),
            _ => {}
        }

        let saved = settings::encode(prefs)
            .and_then(|bytes| directory.save_settings(current.stamp, &bytes).ok());
        if let Some(stamp) = saved {
            current.stamp = stamp;
            current.phase = Phase::Active;
        }

        // Only a failed write with the original file still intact is retryable.
        // Also verify a successful rename before acknowledging a new grant.
        directory
            .check_settings(current.stamp)
            .map_err(|_| Changed)?;
        Ok(saved.is_some())
    }
}

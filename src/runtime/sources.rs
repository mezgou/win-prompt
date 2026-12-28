//! Resolve paths only on a worker and keep the physical home stable during each burst.

use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::UI::Shell::FOLDERID_Profile;

use super::sync;
use crate::app::Binding;
use crate::app::connection::Location;
use crate::app::history::Folder;
use crate::domain::account::{AccountRead, Action, Failure};
use crate::domain::usage::{Digest, HistoryError};
use crate::platform::history::Home;
use crate::platform::local::{known_folder, resolve_scope, scope_id};
use crate::platform::process;

pub(super) fn home() -> io::Result<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(path) if !path.is_empty() => Ok(path.into()),
        _ => Ok(known_folder(&FOLDERID_Profile)?.join(".codex")),
    }
}

pub(super) struct Root {
    pub(super) path: PathBuf,
    pub(super) scope: Digest,
    _lease: Vec<File>,
}

impl Root {
    fn open(path: &Path) -> io::Result<Self> {
        let (path, scope) = resolve_scope(path)?;
        let lease = process::hold_directory(&path)?;
        if scope_id(&path)? != scope || path.to_str().is_none() {
            return Err(io::ErrorKind::InvalidData.into());
        }

        Ok(Self {
            path,
            scope,
            _lease: lease,
        })
    }

    fn history(path: &Path) -> Result<Self, HistoryError> {
        let root = Self::open(path).map_err(|_| HistoryError::ScopeChanged)?;
        Home::bind(&root.path).map_err(|_| HistoryError::ScopeChanged)?;
        Ok(root)
    }

    pub(super) fn approved(
        location: &impl Fn() -> io::Result<PathBuf>,
        expected: Digest,
    ) -> Result<Self, HistoryError> {
        let path = location().map_err(|_| HistoryError::ScopeChanged)?;
        let root = Self::history(&path)?;
        if root.scope != expected {
            return Err(HistoryError::ScopeChanged);
        }
        Ok(root)
    }
}

pub(super) fn history_folder(path: &Path) -> Result<Folder, HistoryError> {
    let root = Root::history(path)?;
    Ok(Folder {
        path: root.path.to_string_lossy().into_owned(),
        scope: root.scope,
    })
}

fn cli_id(exe: &Path) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("WinPrompt Codex installation path v1");
    for unit in exe.as_os_str().encode_wide() {
        hasher.update(&unit.to_le_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// Metadata only. The consent preview never starts a CLI or reads records.
pub(super) fn inspect() -> Result<Location, Failure> {
    let home = home().map_err(|_| Failure::HomeChanged)?;
    let root = Root::open(&home).map_err(|_| Failure::HomeChanged)?;
    let exe = process::installed_cli().ok_or(Failure::MissingCli)?;
    Ok(Location {
        path: root.path.to_string_lossy().into_owned(),
        binding: Binding {
            home: root.scope,
            cli: cli_id(&exe),
        },
    })
}

pub(super) fn account(
    binding: Binding,
    action: Action,
    cancelled: Arc<AtomicBool>,
) -> Result<AccountRead, Failure> {
    if cancelled.load(Ordering::Acquire) {
        return Err(Failure::Cancelled);
    }

    let home = home().map_err(|_| Failure::HomeChanged)?;
    let root = Root::open(&home).map_err(|_| Failure::HomeChanged)?;
    if root.scope != binding.home {
        return Err(Failure::HomeChanged);
    }
    #[cfg(test)]
    if super::response::active() {
        return sync::held(&root.path, action, cancelled);
    }

    let exe = process::installed_cli().ok_or(Failure::MissingCli)?;
    if cli_id(&exe) != binding.cli {
        return Err(Failure::HomeChanged);
    }

    sync::run(&exe, &root.path, action, cancelled)
}

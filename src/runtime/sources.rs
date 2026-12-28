//! Resolve paths only on a worker and keep the physical home stable during each burst.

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
use crate::domain::account::{AccountSnapshot, Action, Failure};
use crate::domain::usage::HistoryError;
use crate::platform::local::{known_folder, scope_id};
use crate::platform::process;

pub(super) fn home() -> io::Result<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(path) if !path.is_empty() => Ok(path.into()),
        _ => Ok(known_folder(&FOLDERID_Profile)?.join(".codex")),
    }
}

pub(super) fn history_folder(path: &Path) -> Result<Folder, HistoryError> {
    let scope = scope_id(path).map_err(|_| HistoryError::ScopeChanged)?;
    let path = path.to_str().ok_or(HistoryError::ScopeChanged)?.to_owned();
    Ok(Folder { path, scope })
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
    let path = home.to_str().ok_or(Failure::HomeChanged)?.to_owned();
    let identity = scope_id(&home).map_err(|_| Failure::HomeChanged)?;
    let exe = process::installed_cli().ok_or(Failure::MissingCli)?;
    Ok(Location {
        path,
        binding: Binding {
            home: identity,
            cli: cli_id(&exe),
        },
    })
}

pub(super) fn account(
    binding: Binding,
    action: Action,
    cancelled: Arc<AtomicBool>,
) -> Result<AccountSnapshot, Failure> {
    if cancelled.load(Ordering::Acquire) {
        return Err(Failure::Cancelled);
    }

    let home = home().map_err(|_| Failure::HomeChanged)?;
    let _guard = process::hold_directory(&home).map_err(|_| Failure::HomeChanged)?;
    if scope_id(&home).ok() != Some(binding.home) {
        return Err(Failure::HomeChanged);
    }
    let exe = process::installed_cli().ok_or(Failure::MissingCli)?;
    if cli_id(&exe) != binding.cli {
        return Err(Failure::HomeChanged);
    }

    sync::run(&exe, &home, action, cancelled)
}

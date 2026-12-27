//! Hold the directory against renames and an exclusive lock against other instances.

mod permissions;

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::mem::DropGuard;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::PCWSTR;

pub(crate) struct Instance {
    _directory: File,
    _lock: File,
}

impl Instance {
    pub(crate) fn acquire() -> io::Result<Option<Self>> {
        let path = known_folder(&FOLDERID_LocalAppData)?.join("WinPrompt");
        Self::at(&path)
    }

    fn at(path: &Path) -> io::Result<Option<Self>> {
        require_local(path)?;
        permissions::create_private(path)?;
        let directory = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        check_entry(&directory, true)?;
        permissions::verify(&directory)?;

        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path.join("instance.lock"))?;
        check_entry(&lock, false)?;

        match lock.try_lock() {
            Ok(()) => Ok(Some(Self {
                _directory: directory,
                _lock: lock,
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }
}

pub(crate) fn known_folder(id: &windows::core::GUID) -> io::Result<PathBuf> {
    // SAFETY: The shell returns an owned, NUL-terminated path for the current user.
    // Copy its UTF-16 units before releasing the COM allocation exactly once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = DropGuard::new(path, |p| CoTaskMemFree(Some(p.0.cast())));
        Ok(OsString::from_wide(path.as_wide()).into())
    }
}

pub(super) fn require_local(path: &Path) -> io::Result<()> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let root = [letter.into(), b':'.into(), b'\\'.into(), 0];

    // SAFETY: root is a NUL-terminated drive root, borrowed only during this call.
    if !path.is_absolute() || unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
        return Err(io::ErrorKind::PermissionDenied.into());
    }

    for parent in path.ancestors().skip(1) {
        if parent.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

pub(super) fn check_entry(file: &File, directory: bool) -> io::Result<()> {
    let metadata = file.metadata()?;
    if metadata.is_dir() != directory
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_instance_lock_survives_a_stale_lock_file() {
        let path = std::env::temp_dir().join(format!("WinPrompt-lock-{}", std::process::id()));
        assert!(!path.exists());

        let first = Instance::at(&path).unwrap().unwrap();
        assert!(Instance::at(&path).unwrap().is_none());
        drop(first);

        assert!(Instance::at(&path).unwrap().is_some());
        std::fs::remove_file(path.join("instance.lock")).unwrap();
        std::fs::remove_dir(path).unwrap();
    }

    #[test]
    fn rejects_network_device_and_relative_locations_before_opening() {
        for path in [
            r"\\example\share\path",
            r"\\?\C:\path",
            "relative",
            "C:path",
        ] {
            assert!(require_local(Path::new(path)).is_err());
        }
    }
}

//! Keep a private local directory and its exclusive instance lock alive through worker shutdown.

mod files;
mod key;
mod permissions;

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::mem::DropGuard;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{HSTRING, PCWSTR};

const SETTINGS: &str = "settings.json";
const SETTINGS_LIMIT: usize = 64 * 1024;
const INDEX_KEY: &str = "index.key";
const DATABASE: &str = "usage.sqlite3";
const QUARANTINE: &str = "usage.sqlite3.invalid";
const SIDECARS: [&str; 3] = [
    "usage.sqlite3-journal",
    "usage.sqlite3-wal",
    "usage.sqlite3-shm",
];

pub(crate) struct Instance(Directory);

#[derive(Clone)]
pub(crate) struct Directory(Arc<Lease>);

struct Lease {
    path: PathBuf,
    id: files::FileId,
    _directory: File,
    _lock: File,
}

impl Instance {
    pub(crate) fn acquire() -> io::Result<Option<Self>> {
        let path = known_folder(&FOLDERID_LocalAppData)?.join("WinPrompt");
        Self::at(&path)
    }

    pub(crate) fn at(path: &Path) -> io::Result<Option<Self>> {
        require_local(path)?;
        permissions::create_private(path)?;
        let directory = open_directory(path)?;
        permissions::verify(&directory)?;
        let id = files::identity(&directory)?;

        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path.join("instance.lock"))?;
        files::verify(&lock)?;

        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
        }

        let lease = Lease {
            path: path.into(),
            id,
            _directory: directory,
            _lock: lock,
        };
        Ok(Some(Self(Directory(Arc::new(lease)))))
    }

    pub(crate) fn directory(&self) -> Directory {
        self.0.clone()
    }
}

impl Directory {
    fn root(&self) -> io::Result<&Path> {
        let path = &self.0.path;
        require_local(path)?;
        let current = open_directory(path)?;
        if files::identity(&current)? != self.0.id {
            return Err(io::ErrorKind::PermissionDenied.into());
        }

        permissions::verify(&current)?;
        Ok(path)
    }

    /// Missing settings are distinct from an unreadable or oversized document.
    pub(crate) fn read_settings(&self) -> io::Result<Option<Vec<u8>>> {
        files::open(&self.root()?.join(SETTINGS))?
            .map(|file| files::read(&file, SETTINGS_LIMIT))
            .transpose()
    }

    /// The caller validates the schema and consent changes before committing.
    pub(crate) fn write_settings(&self, data: &[u8]) -> io::Result<()> {
        if data.len() > SETTINGS_LIMIT {
            return Err(io::ErrorKind::InvalidInput.into());
        }

        files::publish(self.root()?, SETTINGS, true, |file| file.write_all(data))
    }

    /// Validate the database and SQLite's possible adjacent files before opening a connection.
    pub(crate) fn database(&self) -> io::Result<PathBuf> {
        let root = self.root()?;
        if files::open(&root.join(QUARANTINE))?.is_some() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let database = root.join(DATABASE);
        let exists = files::open(&database)?.is_some();
        for name in SIDECARS {
            if files::open(&root.join(name))?.is_some() && !exists {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }

        Ok(database)
    }

    /// Call only after consent. Never mint a new key for an existing index.
    /// The database owner must also match its keyed scope before using any rows.
    pub(crate) fn index_key(&self) -> io::Result<[u8; 32]> {
        let root = self.root()?;
        if let Some(file) = files::open(&root.join(INDEX_KEY))? {
            return key::load(&file, &self.0.id);
        }

        for name in [DATABASE, QUARANTINE].into_iter().chain(SIDECARS) {
            if files::open(&root.join(name))?.is_some() {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }

        files::publish(root, INDEX_KEY, false, |file| key::create(file, &self.0.id))
    }

    /// Isolate a closed, unusable index. Its companions stay private until
    /// the user approves removing or rebuilding this set.
    pub(crate) fn quarantine_index(&self) -> io::Result<()> {
        let root = self.root()?;
        files::isolate(&root.join(DATABASE), &root.join(QUARANTINE))
    }

    /// Close SQLite first. Keep the key until all its index files are gone.
    pub(crate) fn clear_index(&self) -> io::Result<()> {
        let root = self.root()?;
        let names = SIDECARS
            .into_iter()
            .chain([DATABASE, QUARANTINE, INDEX_KEY]);
        files::remove(root, names)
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

// Called only for validated absolute DOS paths. Explicit extended-length syntax
// avoids depending on machine-wide long-path policy for native API calls.
fn native_path(path: &Path) -> HSTRING {
    let mut name = OsString::from(r"\\?\");
    name.push(path.components().collect::<PathBuf>());
    HSTRING::from(name.as_os_str())
}

fn open_directory(path: &Path) -> io::Result<File> {
    let directory = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    check_entry(&directory, true)?;

    Ok(directory)
}

/// Bind consent to both the physical directory and its current normalized name.
/// Reopen and compare before consuming any history, including after a rename.
pub(crate) fn scope_id(path: &Path) -> io::Result<[u8; 32]> {
    resolve_scope(path).map(|(_, id)| id)
}

/// Return the exact DOS name used to bind consent, including the on-disk case.
pub(crate) fn resolve_scope(path: &Path) -> io::Result<(PathBuf, [u8; 32])> {
    require_local(path)?;
    let directory = open_directory(path)?;
    let id = files::identity(&directory)?;

    let mut name = vec![0; 260];
    let length = loop {
        // SAFETY: The directory is open, the exclusive output slice carries its capacity,
        // and a short buffer returns the required length including the terminator.
        let size = unsafe {
            GetFinalPathNameByHandleW(files::handle(&directory), &mut name, VOLUME_NAME_DOS)
        } as usize;
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        if size < name.len() {
            break size;
        }
        if size > 32_768 || size == name.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        name.resize(size, 0);
    };

    let path = name[..length]
        .strip_prefix(&br"\\?\".map(u16::from))
        .ok_or(io::ErrorKind::InvalidData)?;
    let resolved = PathBuf::from(OsString::from_wide(path));
    require_local(&resolved)?;

    let mut context = blake3::Hasher::new_derive_key("WinPrompt history consent root v1");
    context.update(&id);
    for unit in path {
        context.update(&unit.to_le_bytes());
    }
    Ok((resolved, *context.finalize().as_bytes()))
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

    for component in path.components().skip(2) {
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let bytes = name.as_encoded_bytes();
        if bytes.contains(&0) || bytes.contains(&b':') || matches!(bytes.last(), Some(b' ' | b'.'))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }

    // Visit ancestors from the drive down so probing a descendant cannot follow
    // an already redirected parent (including a junction to a network location).
    let parents: Vec<_> = path.ancestors().skip(1).collect();
    for parent in parents.into_iter().rev() {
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
mod tests;

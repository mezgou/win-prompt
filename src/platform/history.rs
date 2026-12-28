//! Validate history paths and opened file identities before a byte reaches the parser.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, ReadDir};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED, FILE_ID_INFO, FILE_NAME_NORMALIZED,
    FILE_STANDARD_INFO, FileIdInfo, FileStandardInfo, GetDriveTypeW, GetFileInformationByHandleEx,
    GetFinalPathNameByHandleW,
};
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::core::PCWSTR;

pub(super) const ROOTS: [&str; 2] = ["sessions", "archived_sessions"];

fn reject() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn disk(path: &Path) -> io::Result<()> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(reject());
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(reject());
    };
    if !path.is_absolute() {
        return Err(reject());
    }

    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated drive root, live until the synchronous query returns.
    let drive = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if drive != DRIVE_FIXED {
        return Err(reject());
    }

    Ok(())
}

fn inspect(base: &Path, relative: &Path) -> io::Result<PathBuf> {
    let mut path = base.to_owned();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(reject());
        };
        if name.encode_wide().any(|ch| ch == b':' as u16) {
            return Err(reject());
        }

        path.push(name);
        let attrs = path.symlink_metadata()?.file_attributes();
        if attrs & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_OFFLINE.0) != 0 {
            return Err(reject());
        }
    }

    Ok(path)
}

fn opened(path: &Path, directory: bool, overlapped: bool) -> io::Result<File> {
    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT.0;
    if overlapped {
        flags |= FILE_FLAG_OVERLAPPED.0;
    }
    if directory {
        flags |= FILE_FLAG_BACKUP_SEMANTICS.0;
    }

    // OpenOptions permits existing writers and shared deletes by default on Windows.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    let metadata = file.metadata()?;
    if metadata.is_dir() != directory
        || metadata.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_OFFLINE.0)
            != 0
    {
        return Err(reject());
    }

    Ok(file)
}

fn file_id(file: &File) -> io::Result<[u8; 24]> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the File owns the live handle and info is an exact writable FILE_ID_INFO buffer.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }?;

    let mut id = [0; 24];
    id[..8].copy_from_slice(&info.VolumeSerialNumber.to_le_bytes());
    id[8..].copy_from_slice(&info.FileId.Identifier);

    Ok(id)
}

fn single_link(file: &File) -> io::Result<bool> {
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the borrowed handle outlives this call and info matches FileStandardInfo exactly.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    }?;

    Ok(info.NumberOfLinks == 1)
}

fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0_u16; 512];
    loop {
        // SAFETY: File owns the handle. The binding passes the full writable slice and its size.
        let count = unsafe {
            GetFinalPathNameByHandleW(
                HANDLE(file.as_raw_handle()),
                &mut buffer,
                FILE_NAME_NORMALIZED,
            )
        } as usize;
        if count == 0 {
            return Err(io::Error::last_os_error());
        }
        if count < buffer.len() {
            return Ok(OsString::from_wide(&buffer[..count]).into());
        }
        if count > 32768 || count == buffer.len() {
            return Err(reject());
        }

        buffer.resize(count, 0);
    }
}

pub(crate) struct Home {
    original: PathBuf,
    canonical: PathBuf,
    pub(crate) id: [u8; 24],
}

impl Home {
    pub(crate) fn bind(home: &Path) -> io::Result<Self> {
        disk(home)?;

        let mut parts = home.components();
        let base: PathBuf = parts.by_ref().take(2).collect();
        let path = inspect(&base, parts.as_path())?;
        if path == base {
            return Err(reject());
        }

        let file = opened(&path, true, false)?;
        let canonical = final_path(&file)?;
        disk(&canonical)?;

        Ok(Self {
            original: path,
            canonical,
            id: file_id(&file)?,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.canonical
    }

    pub(crate) fn check(&self) -> io::Result<()> {
        let current = Self::bind(&self.original)?;
        if current.id != self.id || current.canonical != self.canonical {
            return Err(reject());
        }

        Ok(())
    }

    pub(crate) fn relative<'a>(&self, path: &'a Path) -> io::Result<&'a Path> {
        let relative = path
            .strip_prefix(&self.canonical)
            .or_else(|_| path.strip_prefix(&self.original))
            .map_err(|_| reject())?;
        if !ROOTS.iter().any(|name| relative.starts_with(name)) {
            return Err(reject());
        }

        Ok(relative)
    }

    fn verify(&self, path: &Path, directory: bool) -> io::Result<File> {
        let path = inspect(&self.canonical, self.relative(path)?)?;
        let file = opened(&path, directory, false)?;
        if final_path(&file)? != path {
            return Err(reject());
        }

        Ok(file)
    }

    pub(super) fn watch_directory(&self, path: &Path) -> io::Result<File> {
        let path = if path == self.canonical {
            self.canonical.clone()
        } else {
            inspect(&self.canonical, self.relative(path)?)?
        };
        let file = opened(&path, true, true)?;
        if final_path(&file)? != path || (path == self.canonical && file_id(&file)? != self.id) {
            return Err(reject());
        }

        Ok(file)
    }

    pub(crate) fn entries(&self, path: &Path) -> io::Result<ReadDir> {
        let directory = self.verify(path, true)?;
        let entries = fs::read_dir(final_path(&directory)?)?;
        Ok(entries)
    }

    pub(crate) fn source(&self, path: &Path) -> io::Result<(File, [u8; 24])> {
        let valid = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.starts_with("rollout-") && name.trim_suffix(".zst").ends_with(".jsonl")
            });
        if !valid {
            return Err(reject());
        }

        let file = self.verify(path, false)?;
        let id = file_id(&file)?;
        if id[..8] != self.id[..8] || !single_link(&file)? {
            return Err(reject());
        }

        Ok((file, id))
    }
}

//! Validate private files and keep mutations tied to the checked file handles.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::mem::{DropGuard, offset_of};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr;

use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_BASIC_INFO, FILE_DISPOSITION_INFO,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_RENAME_INFO, FILE_SHARE_READ, FileBasicInfo,
    FileDispositionInfo, FileIdInfo, FileRenameInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, SetFileInformationByHandle,
};

use super::{check_entry, key, permissions};

pub(super) type FileId = [u8; 24];

pub(super) fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

pub(super) fn identity(file: &File) -> io::Result<FileId> {
    let mut info = FILE_ID_INFO::default();

    // SAFETY: The borrowed handle and correctly sized FileIdInfo buffer live through the call.
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileIdInfo,
            ptr::from_mut(&mut info).cast(),
            size_of_val(&info) as u32,
        )?;
    }

    let mut id = [0; 24];
    id[..8].copy_from_slice(&info.VolumeSerialNumber.to_le_bytes());
    id[8..].copy_from_slice(&info.FileId.Identifier);
    Ok(id)
}

pub(super) fn change_time(file: &File) -> io::Result<i64> {
    let mut info = FILE_BASIC_INFO::default();

    // SAFETY: FileBasicInfo writes to this exact record during the call on a borrowed handle.
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileBasicInfo,
            ptr::from_mut(&mut info).cast(),
            size_of_val(&info) as u32,
        )?;
    }

    Ok(info.ChangeTime)
}

pub(super) fn verify(file: &File) -> io::Result<()> {
    check_entry(file, false)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();

    // SAFETY: The handle is borrowed from file and info is an initialized output buffer.
    unsafe { GetFileInformationByHandle(handle(file), &mut info)? };
    if info.nNumberOfLinks != 1 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }

    permissions::verify(file)
}

pub(super) fn open(path: &Path) -> io::Result<Option<File>> {
    checked(path, GENERIC_READ.0, FILE_SHARE_READ.0)
}

fn checked(path: &Path, access: u32, share: u32) -> io::Result<Option<File>> {
    let result = OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path);

    match result {
        Ok(file) => {
            verify(&file)?;
            Ok(Some(file))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn read(mut file: &File, limit: usize) -> io::Result<Vec<u8>> {
    let len = file.metadata()?.len();
    if len > limit as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }

    let mut data = vec![0; len as usize];
    file.read_exact(&mut data)?;
    Ok(data)
}

pub(super) fn publish<T>(
    path: &Path,
    name: &str,
    replacement: impl FnOnce() -> io::Result<Option<File>>,
    write: impl FnOnce(&mut File) -> io::Result<T>,
) -> io::Result<T> {
    let destination = path.join(name);
    let mut nonce = [0; 16];
    key::random(&mut nonce)?;
    let temp = path.join(format!(".{:032x}.tmp", u128::from_le_bytes(nonce)));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .access_mode(GENERIC_READ.0 | GENERIC_WRITE.0 | DELETE.0)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(temp)?;
    let mut file = DropGuard::new(file, |file| {
        let _ = delete_on_close(&file, true);
    });

    // A killed worker must not leave a second copy of the user's data while writing.
    verify(&file)?;
    delete_on_close(&file, true)?;
    let value = write(&mut file)?;
    file.sync_all()?;

    rename(&file, &destination, || {
        // Check after flushing and preparing the rename buffer. Hold the
        // previous file until the last possible moment before replacement.
        let current = replacement()?;
        delete_on_close(&file, false)?;
        Ok(current.is_some())
    })?;
    drop(DropGuard::dismiss(file));
    Ok(value)
}

fn rename(
    file: &File,
    destination: &Path,
    replace: impl FnOnce() -> io::Result<bool>,
) -> io::Result<()> {
    let name = super::native_path(destination);
    if name.len() >= 32_768 {
        return Err(io::ErrorKind::InvalidInput.into());
    }

    // FILE_RENAME_INFO ends in a flexible UTF-16 array. Reserve its header,
    // a terminating zero and the full absolute destination on the same volume.
    const _: () = assert!(align_of::<usize>() >= align_of::<FILE_RENAME_INFO>());
    let length = size_of_val(&name[..]);
    let bytes = size_of::<FILE_RENAME_INFO>() + length;
    let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();

    // SAFETY: The zeroed, aligned buffer extends past the filename and its NUL.
    // The source handle has DELETE access. All storage outlives the synchronous rename.
    unsafe {
        (*info).FileNameLength = length as u32;
        let target = info
            .cast::<u8>()
            .add(offset_of!(FILE_RENAME_INFO, FileName));
        ptr::copy_nonoverlapping(name.as_ptr(), target.cast(), name.len());
    }

    // The destination cannot stay open through FileRenameInfo. The private
    // instance lock serializes WinPrompt writers. A first creation must never
    // replace a file that appears after validation.
    let replace = replace()?;
    // SAFETY: The prepared record is still live and the same handle owns the source.
    unsafe {
        (*info).Anonymous.ReplaceIfExists = replace;
        SetFileInformationByHandle(handle(file), FileRenameInfo, info.cast(), bytes as u32)?;
    }
    Ok(())
}

pub(super) fn isolate(source: &Path, destination: &Path) -> io::Result<()> {
    if let Some(file) = checked(source, GENERIC_READ.0 | DELETE.0, 0)? {
        rename(&file, destination, || Ok(false))?;
    }
    Ok(())
}

pub(super) fn exclusive(path: &Path) -> io::Result<Option<File>> {
    let file = checked(path, GENERIC_READ.0 | DELETE.0, 0)?;
    if let Some(current) = &file
        && current.metadata()?.permissions().readonly()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }

    Ok(file)
}

pub(super) fn remove(files: Vec<File>) -> io::Result<()> {
    // All handles stay exclusive until the whole set has accepted deletion.
    // Undo earlier dispositions on failure and always close the key last.
    for (index, file) in files.iter().enumerate() {
        if let Err(error) = delete_on_close(file, true) {
            for earlier in &files[..index] {
                let _ = delete_on_close(earlier, false);
            }
            return Err(error);
        }
    }

    for file in files {
        drop(file);
    }
    Ok(())
}

fn delete_on_close(file: &File, delete: bool) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };

    // SAFETY: The handle has DELETE access. The disposition applies only to
    // this object and the correctly sized buffer outlives the synchronous call.
    unsafe {
        SetFileInformationByHandle(
            handle(file),
            FileDispositionInfo,
            ptr::from_ref(&info).cast(),
            size_of_val(&info) as u32,
        )?;
    }
    Ok(())
}

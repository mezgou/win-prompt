//! User-scoped DPAPI protection for one random per-index key.

use std::fs::File;
use std::io::{self, Write};
use std::mem::DropGuard;
use std::{ptr, slice};

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
    CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

use super::files::{self, FileId};

const MAX_BLOB: usize = 64 * 1024;

pub(super) fn random(bytes: &mut [u8]) -> io::Result<()> {
    // SAFETY: The system provider needs no algorithm handle. The short output slice is
    // exclusively borrowed and we check NTSTATUS before consuming any bytes.
    unsafe { BCryptGenRandom(None, bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok()? };
    Ok(())
}

pub(super) fn create(file: &mut File, root: &FileId) -> io::Result<[u8; 32]> {
    let mut frame = DropGuard::new(vec![0u8; 64], |mut bytes| wipe(&mut bytes));
    let (key, checksum) = frame.split_at_mut(32);
    random(key)?;
    checksum.copy_from_slice(binding(file, root, key)?.as_bytes());

    dpapi(&frame, Operation::Protect, |protected| {
        file.write_all(protected)
    })?;
    frame[..32]
        .try_into()
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

pub(super) fn load(file: &File, root: &FileId) -> io::Result<[u8; 32]> {
    let protected = files::read(file, MAX_BLOB)?;
    if protected.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }

    dpapi(&protected, Operation::Unprotect, |frame| {
        let (key, checksum) = frame
            .split_first_chunk::<32>()
            .ok_or(io::ErrorKind::InvalidData)?;
        if binding(file, root, key)? != *checksum {
            return Err(io::ErrorKind::InvalidData.into());
        }

        Ok(*key)
    })
}

// DPAPI can return corrupted plaintext on some malformed inputs. Include a
// checksum inside its envelope, bound to the directory and this exact key file.
fn binding(file: &File, root: &FileId, key: &[u8]) -> io::Result<blake3::Hash> {
    let mut hash = blake3::Hasher::new_derive_key("WinPrompt DPAPI index key v1");
    hash.update(root);
    hash.update(&files::identity(file)?);
    hash.update(key);
    Ok(hash.finalize())
}

enum Operation {
    Protect,
    Unprotect,
}

fn dpapi<T>(
    input: &[u8],
    operation: Operation,
    consume: impl FnOnce(&[u8]) -> io::Result<T>,
) -> io::Result<T> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: input
            .len()
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidInput)?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();

    // SAFETY: DPAPI reads the borrowed input and fills one new LocalAlloc output.
    // No UI, machine-wide protection, optional data or description is requested.
    unsafe {
        match operation {
            Operation::Protect => CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )?,
            Operation::Unprotect => CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .map_err(|_| io::ErrorKind::InvalidData)?,
        }
    }

    if output.pbData.is_null() {
        return Err(io::ErrorKind::InvalidData.into());
    }

    // SAFETY: The successful call returned cbData initialized bytes on this 64-bit target.
    // The guard owns the allocation, clears it and frees it once after the borrow ends.
    unsafe {
        let output = DropGuard::new(output, |blob| {
            wipe(slice::from_raw_parts_mut(blob.pbData, blob.cbData as usize));
            let _ = LocalFree(Some(HLOCAL(blob.pbData.cast())));
        });
        let bytes = slice::from_raw_parts(output.pbData, output.cbData as usize);
        if bytes.is_empty() || bytes.len() > MAX_BLOB {
            return Err(io::ErrorKind::InvalidData.into());
        }

        consume(bytes)
    }
}

fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: Each byte is exclusively borrowed from the live allocation.
        // Volatile writes prevent elision immediately before deallocation.
        unsafe { ptr::write_volatile(byte, 0) };
    }
}

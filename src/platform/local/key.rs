//! Cryptographically random names for private temporary files.

use std::io;

use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

pub(super) fn random(bytes: &mut [u8]) -> io::Result<()> {
    // SAFETY: The system provider needs no algorithm handle. The short output slice is
    // exclusively borrowed and we check NTSTATUS before consuming any bytes.
    unsafe { BCryptGenRandom(None, bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok()? };
    Ok(())
}

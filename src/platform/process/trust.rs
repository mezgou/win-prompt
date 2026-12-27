//! Validate the file we will execute. No network fetches, prompts or shell expansion.

use std::fs::File;
use std::io;
use std::mem::DropGuard;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr;

use windows::Win32::Foundation::{HANDLE, HWND, INVALID_HANDLE_VALUE};
use windows::Win32::Security::Cryptography::{
    CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_COMMON_NAME, szOID_ORGANIZATION_NAME,
};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
    WTD_UI_NONE, WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::Win32::Storage::FileSystem::{
    FILE_BASIC_INFO, FILE_ID_INFO, FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx,
    GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Stamp {
    volume: u64,
    id: [u8; 16],
    changed: i64,
    modified: i64,
    length: u64,
}

pub(super) fn check_path(open: &File, path: &Path) -> io::Result<()> {
    let expected: Vec<_> = r"\\?\"
        .encode_utf16()
        .chain(path.as_os_str().encode_wide())
        .collect();
    let mut actual = vec![0_u16; expected.len() + 1];

    // SAFETY: The caller holds the file or directory open. The slice describes its
    // exact writable capacity. Never inspect a truncated result.
    let length = unsafe {
        GetFinalPathNameByHandleW(HANDLE(open.as_raw_handle()), &mut actual, VOLUME_NAME_DOS)
    };
    if length as usize != expected.len() || actual[..expected.len()] != expected {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) fn stamp(image: &File) -> io::Result<Stamp> {
    let file = HANDLE(image.as_raw_handle());
    let mut id = FILE_ID_INFO::default();
    let mut basic = FILE_BASIC_INFO::default();

    // SAFETY: Both typed outputs match their class. Use them only on success,
    // with the caller holding the file open for the entire query.
    unsafe {
        GetFileInformationByHandleEx(
            file,
            FileIdInfo,
            ptr::from_mut(&mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )?;
        GetFileInformationByHandleEx(
            file,
            FileBasicInfo,
            ptr::from_mut(&mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )?;
    }

    Ok(Stamp {
        volume: id.VolumeSerialNumber,
        id: id.FileId.Identifier,
        changed: basic.ChangeTime,
        modified: basic.LastWriteTime,
        length: image.metadata()?.len(),
    })
}

pub(super) fn signed_by_openai(image: &File, path: &Path) -> bool {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(name.as_ptr()),
        hFile: HANDLE(image.as_raw_handle()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };

    let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let owner = HWND(INVALID_HANDLE_VALUE.0);
    // SAFETY: The file handle, NUL-terminated name and selected file union arm remain
    // valid for both WinVerifyTrust calls, including any error cleanup.
    let valid = unsafe { WinVerifyTrust(owner, &mut policy, ptr::from_mut(&mut data).cast()) == 0 };
    let state = DropGuard::new(&mut data, |state| {
        state.dwStateAction = WTD_STATEACTION_CLOSE;
        // SAFETY: Close exactly the state produced by the preceding verification.
        unsafe { WinVerifyTrust(owner, &mut policy, ptr::from_mut(state).cast()) };
    });

    valid && !state.hWVTStateData.is_invalid() && publisher(state.hWVTStateData)
}

fn publisher(state: HANDLE) -> bool {
    const EXPECTED: &str = "OpenAI OpCo, LLC";

    // SAFETY: The enclosing trust operation owns this successful verification state.
    // These are borrowed pointers. Check every lookup before following the next link.
    unsafe {
        let data = WTHelperProvDataFromStateData(state);
        if data.is_null() {
            return false;
        }
        let signer = WTHelperGetProvSignerFromChain(data, 0, false, 0);
        if signer.is_null() {
            return false;
        }
        let Some(cert) = WTHelperGetProvCertFromChain(signer, 0).as_ref() else {
            return false;
        };
        if cert.pCert.is_null() {
            return false;
        }

        for oid in [szOID_COMMON_NAME, szOID_ORGANIZATION_NAME] {
            let mut buffer = [0_u16; 128];
            let length = CertGetNameStringW(
                cert.pCert,
                CERT_NAME_ATTR_TYPE,
                0,
                Some(oid.as_ptr().cast()),
                Some(&mut buffer),
            ) as usize;
            if length != EXPECTED.len() + 1
                || !EXPECTED
                    .encode_utf16()
                    .eq(buffer[..length - 1].iter().copied())
            {
                return false;
            }
        }
        true
    }
}

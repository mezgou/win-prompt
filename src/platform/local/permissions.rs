//! Constrain new data to the owner, SYSTEM and administrators.
//! Never change permissions on a pre-existing directory.

use std::fs::File;
use std::io;
use std::mem::DropGuard;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetTokenInformation, IsValidAcl, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid, WinLocalSystemSid,
};
use windows::Win32::Storage::FileSystem::CreateDirectoryW;
use windows::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, w};

pub(super) fn create_private(path: &Path) -> io::Result<()> {
    let path = HSTRING::from(path.as_os_str());

    // SAFETY: The OS allocates a self-relative security descriptor. The guard keeps
    // it alive through CreateDirectoryW, which copies it and does not retain path.
    unsafe {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
        let descriptor = DropGuard::new(descriptor, |d| {
            let _ = LocalFree(Some(HLOCAL(d.0)));
        });
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };

        match CreateDirectoryW(&path, Some(&attributes)) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

pub(super) fn verify(directory: &File) -> io::Result<()> {
    let mut user = [0usize; 32];
    let mut owner = PSID::default();
    let mut acl = ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();

    // SAFETY: The aligned buffer fits TOKEN_USER plus a maximum-length SID.
    // OpenProcessToken transfers one handle. Both SID buffers outlive all comparisons.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let token = OwnedHandle::from_raw_handle(token.0);
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenUser,
            Some(user.as_mut_ptr().cast()),
            size_of_val(&user) as u32,
            &mut 0,
        )?;
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;

        GetSecurityInfo(
            HANDLE(directory.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut acl),
            None,
            Some(&mut descriptor),
        )
        .ok()?;
        let _descriptor = DropGuard::new(descriptor, |d| {
            let _ = LocalFree(Some(HLOCAL(d.0)));
        });
        if owner.is_invalid()
            || EqualSid(owner, sid).is_err()
            || acl.is_null()
            || !IsValidAcl(acl).as_bool()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }

        // GetAce returns entries inside the live security descriptor. Only the
        // standard allow layout has a SID at this offset. Reject other layouts.
        for index in 0..(*acl).AceCount {
            let mut ace = ptr::null_mut();
            GetAce(acl, index.into(), &mut ace)?;
            let header = *ace.cast::<ACE_HEADER>();
            if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE
                || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }

            let trustee =
                PSID(ptr::addr_of_mut!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast());
            if EqualSid(trustee, sid).is_err()
                && !IsWellKnownSid(trustee, WinLocalSystemSid).as_bool()
                && !IsWellKnownSid(trustee, WinBuiltinAdministratorsSid).as_bool()
                && !IsWellKnownSid(trustee, WinCreatorOwnerRightsSid).as_bool()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
    }
    Ok(())
}

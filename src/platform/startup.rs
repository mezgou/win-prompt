//! Optional per-user startup. Inspect the current registration on the local worker.
//! Only an explicit preference change may add or remove this installation's command.

use std::io;
use std::mem::DropGuard;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, Prefix};
use std::ptr;

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{CommitTransaction, CreateTransaction};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_ROUTINE_FLAGS, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_BINARY,
    RRF_RT_REG_DWORD, RegCloseKey, RegCreateKeyTransactedW, RegDeleteValueW, RegGetValueW,
    RegOpenKeyExW, RegOpenKeyTransactedW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

const NAME: PCWSTR = w!("WinPrompt");
const MAX_COMMAND: usize = 260;
const REGISTRATION: Location = Location {
    root: HKEY_CURRENT_USER,
    path: w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
};
const POLICY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer");
const APPROVAL: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");

pub(crate) fn registered() -> io::Result<bool> {
    let expected = command(&std::env::current_exe()?)?;
    Ok(REGISTRATION.owned(&expected)? && permitted()?)
}

pub(crate) fn set(enabled: bool) -> io::Result<()> {
    let expected = command(&std::env::current_exe()?)?;
    if enabled && !permitted()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }

    REGISTRATION.change(&expected, enabled)?;
    if REGISTRATION.owned(&expected)? != enabled {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn command(exe: &Path) -> io::Result<Vec<u8>> {
    let local = matches!(exe.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_)));
    if !local || !exe.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }

    let path: Vec<_> = exe.as_os_str().encode_wide().collect();
    let quote = u16::from(b'"');
    if path.len() + 2 > MAX_COMMAND || path.iter().any(|&unit| unit < 32 || unit == quote) {
        return Err(io::ErrorKind::InvalidInput.into());
    }

    Ok([quote]
        .into_iter()
        .chain(path)
        .chain([quote, 0])
        .flat_map(u16::to_le_bytes)
        .collect())
}

fn permitted() -> io::Result<bool> {
    let machine = disabled(HKEY_LOCAL_MACHINE)?;
    let blocked = match machine {
        Some(blocked) => blocked,
        None => disabled(HKEY_CURRENT_USER)?.unwrap_or(false),
    };
    if blocked {
        return Ok(false);
    }

    // Explorer owns this optional, undocumented record. Recognize only the standard
    // enabled marker and never clear or rewrite a Windows startup decision.
    let marker = setting::<12>(HKEY_CURRENT_USER, APPROVAL, NAME, RRF_RT_REG_BINARY)?;
    Ok(approved(marker))
}

fn approved(marker: Option<[u8; 12]>) -> bool {
    marker.is_none_or(|bytes| bytes == [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
}

fn disabled(root: HKEY) -> io::Result<Option<bool>> {
    let policy = setting(root, POLICY, w!("DisableCurrentUserRun"), RRF_RT_REG_DWORD)?;
    Ok(policy.map(|bytes| u32::from_le_bytes(bytes) != 0))
}

fn setting<const N: usize>(
    root: HKEY,
    path: PCWSTR,
    name: PCWSTR,
    kind: REG_ROUTINE_FLAGS,
) -> io::Result<Option<[u8; N]>> {
    let mut buffer = [0; N];
    let mut bytes = N as u32;

    // SAFETY: Names refer to static NUL-terminated strings. The fixed buffer and
    // count remain live and are inspected only on success with the exact length.
    let status = unsafe {
        RegGetValueW(
            root,
            path,
            name,
            kind,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if missing(status) {
        return Ok(None);
    }
    status.ok()?;
    if bytes as usize != N {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(buffer))
}

#[derive(Clone, Copy)]
struct Location {
    root: HKEY,
    path: PCWSTR,
}

impl Location {
    fn owned(self, expected: &[u8]) -> io::Result<bool> {
        let mut key = HKEY::default();
        // SAFETY: The root is valid and the static subkey is nonempty. This call
        // borrows the output slot and transfers a new key only on success.
        let status =
            unsafe { RegOpenKeyExW(self.root, self.path, None, KEY_QUERY_VALUE, &mut key) };
        if missing(status) {
            return Ok(false);
        }
        status.ok()?;
        let key = DropGuard::new(key, close_key);

        Ok(matches!(entry(*key, expected)?, Entry::Owned))
    }

    fn change(self, expected: &[u8], enabled: bool) -> io::Result<()> {
        // Keep ownership validation and mutation in the same registry transaction.
        // Closing the last handle rolls back any early return before commit.
        // SAFETY: Null optional arguments select a noninheritable, private transaction.
        // Transfer its sole successful handle to OwnedHandle immediately.
        let transaction = unsafe {
            let raw = CreateTransaction(ptr::null_mut(), ptr::null_mut(), 0, 0, 0, 2000, None)?;
            OwnedHandle::from_raw_handle(raw.0)
        };
        let handle = HANDLE(transaction.as_raw_handle());
        let access = KEY_QUERY_VALUE | KEY_SET_VALUE;
        let mut key = HKEY::default();

        // SAFETY: The transaction, root and static subkey live through this call.
        // Only a successful operation initializes the output key.
        let status = unsafe {
            if enabled {
                RegCreateKeyTransactedW(
                    self.root,
                    self.path,
                    None,
                    None,
                    REG_OPTION_NON_VOLATILE,
                    access,
                    None,
                    &mut key,
                    None,
                    handle,
                    None,
                )
            } else {
                RegOpenKeyTransactedW(self.root, self.path, None, access, &mut key, handle, None)
            }
        };
        if !enabled && missing(status) {
            return Ok(());
        }
        status.ok()?;
        let key = DropGuard::new(key, close_key);

        match (enabled, entry(*key, expected)?) {
            (true, Entry::Foreign) => return Err(io::ErrorKind::AlreadyExists.into()),
            (true, Entry::Missing) => {
                // SAFETY: The key is writable. The quoted REG_SZ includes its NUL terminator.
                unsafe { RegSetValueExW(*key, NAME, None, REG_SZ, Some(expected)).ok()? };
            }
            (false, Entry::Owned) => {
                // SAFETY: Only this exact named value matched inside the transaction.
                unsafe { RegDeleteValueW(*key, NAME).ok()? };
            }
            _ => return Ok(()),
        }

        drop(key);
        // SAFETY: The transaction is still owned and has not already been committed.
        unsafe { CommitTransaction(handle)? };
        Ok(())
    }
}

enum Entry {
    Missing,
    Owned,
    Foreign,
}

fn entry(key: HKEY, expected: &[u8]) -> io::Result<Entry> {
    let mut kind = REG_VALUE_TYPE::default();
    let mut data = [0; (MAX_COMMAND + 1) * 2];
    let mut bytes = data.len() as u32;

    // SAFETY: The open key permits querying and the bounded buffer has exactly
    // the advertised capacity. Compare raw bytes without appending a missing NUL.
    let status = unsafe {
        RegQueryValueExW(
            key,
            NAME,
            None,
            Some(&mut kind),
            Some(data.as_mut_ptr()),
            Some(&mut bytes),
        )
    };
    if missing(status) {
        return Ok(Entry::Missing);
    }
    if status == ERROR_MORE_DATA {
        return Ok(Entry::Foreign);
    }
    status.ok()?;

    Ok(
        if kind == REG_SZ && data.get(..bytes as usize) == Some(expected) {
            Entry::Owned
        } else {
            Entry::Foreign
        },
    )
}

fn missing(status: WIN32_ERROR) -> bool {
    matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
}

fn close_key(key: HKEY) {
    // SAFETY: Called once for each owned key returned by an open or create operation.
    let _ = unsafe { RegCloseKey(key) };
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use windows::Win32::System::Registry::{
        KEY_ALL_ACCESS, REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY, RegCreateKeyExW,
        RegDeleteKeyW,
    };
    use windows::core::HSTRING;

    use super::*;

    #[test]
    fn command_preserves_unicode_quotes_and_the_terminator() {
        let path = Path::new(r"C:\Apps\日本語 11\win-prompt.exe");
        let expected = "\"C:\\Apps\\日本語 11\\win-prompt.exe\"\0";

        let encoded = command(path).unwrap();

        assert!(
            expected
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .eq(encoded)
        );
    }

    #[test]
    fn rejects_relative_unquoted_and_overlong_commands() {
        for invalid in [
            r"relative.exe",
            r"C:relative.exe",
            "C:\\a\"b.exe",
            "C:\\a\0b.exe",
        ] {
            assert!(command(Path::new(invalid)).is_err());
        }

        let fits = format!("C:\\{}.exe", "a".repeat(251));
        assert_eq!(
            command(Path::new(&fits)).unwrap().len(),
            (MAX_COMMAND + 1) * 2
        );
        let too_long = format!("C:\\{}.exe", "a".repeat(252));
        assert!(command(Path::new(&too_long)).is_err());
    }

    #[test]
    fn unknown_or_disabled_explorer_state_is_preserved() {
        assert!(approved(None));
        assert!(approved(Some([2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])));
        assert!(!approved(Some([3, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1])));
        assert!(!approved(Some([255; 12])));
    }

    #[test]
    fn transaction_touches_only_an_exact_registration_in_a_disposable_namespace() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = HSTRING::from(format!(
            r"Software\WinPromptFixture-{}-{nonce}",
            std::process::id()
        ));
        let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
        let mut root = HKEY::default();

        // SAFETY: Create an isolated fixture outside any Windows startup or policy key.
        // Validate that this is a new allocation before using it or arranging cleanup.
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &name,
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_ALL_ACCESS,
                None,
                &mut root,
                Some(&mut disposition),
            )
            .ok()
            .unwrap();
        }
        let root = DropGuard::new(root, |root| {
            if disposition == REG_CREATED_NEW_KEY {
                // SAFETY: These exact two nonrecursive keys belong solely to this fixture.
                unsafe {
                    let _ = RegDeleteKeyW(root, w!("Fixture"));
                    let _ = RegDeleteKeyW(HKEY_CURRENT_USER, &name);
                }
            }
            close_key(root);
        });
        assert_eq!(disposition, REG_CREATED_NEW_KEY);
        let location = Location {
            root: *root,
            path: w!("Fixture"),
        };
        let first = command(Path::new(r"C:\Fake\one.exe")).unwrap();
        let other = command(Path::new(r"C:\Fake\two.exe")).unwrap();

        assert!(!location.owned(&first).unwrap());
        location.change(&first, false).unwrap();
        location.change(&first, true).unwrap();
        location.change(&first, true).unwrap();
        assert!(location.owned(&first).unwrap());
        assert!(!location.owned(&other).unwrap());

        let conflict = location.change(&other, true).unwrap_err();
        assert_eq!(conflict.kind(), io::ErrorKind::AlreadyExists);
        location.change(&other, false).unwrap();
        assert!(location.owned(&first).unwrap());
        location.change(&first, false).unwrap();
        assert!(!location.owned(&first).unwrap());
        drop(root);

        let mut check = HKEY::default();
        // SAFETY: The fixture path is still live. Close a key if cleanup failed.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &name, None, KEY_QUERY_VALUE, &mut check) };
        if status.is_ok() {
            close_key(check);
        }
        assert!(missing(status));
    }
}

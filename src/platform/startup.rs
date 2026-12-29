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
    REG_OPTION_NON_VOLATILE, REG_ROUTINE_FLAGS, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
    RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RegCloseKey, RegCreateKeyTransactedW, RegDeleteValueW,
    RegGetValueW, RegOpenKeyExW, RegOpenKeyTransactedW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

use crate::app::preferences::{Registration, StartupAction, StartupResult};

const NAME: PCWSTR = w!("WinPrompt");
const MAX_COMMAND: usize = 260;
const EDIT: REG_SAM_FLAGS = REG_SAM_FLAGS(KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0);
const REGISTRATION: Location = Location {
    root: HKEY_CURRENT_USER,
    path: w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
    edit_access: EDIT,
};
const POLICY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer");
const APPROVAL: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");

/// Keep the decision behind the last tray state on the local worker. A retry
/// carries no authority to alter a different command or Windows decision.
#[derive(Eq, PartialEq)]
struct Snapshot {
    command: Vec<u8>,
    state: Registration,
    approval: Option<Approval>,
}

pub(crate) fn registration() -> impl FnMut(StartupAction) -> StartupResult + Send {
    let mut previous = None;
    move |action| {
        let expected = std::env::current_exe().and_then(|path| command(&path));
        REGISTRATION.perform(&mut previous, action, expected, approval)
    }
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Approval {
    Implicit,
    Explicit,
    Disabled,
}

fn approval() -> io::Result<Approval> {
    let machine = disabled(HKEY_LOCAL_MACHINE)?;
    let blocked = match machine {
        Some(blocked) => blocked,
        None => disabled(HKEY_CURRENT_USER)?.unwrap_or(false),
    };
    if blocked {
        return Ok(Approval::Disabled);
    }

    let marker = setting::<12>(HKEY_CURRENT_USER, APPROVAL, NAME, RRF_RT_REG_BINARY)?;
    explorer(marker)
}

fn explorer(marker: Option<[u8; 12]>) -> io::Result<Approval> {
    // Explorer owns this optional, undocumented record. Only a disabled
    // marker may carry a timestamp. Leave unfamiliar records untouched.
    match marker {
        None => Ok(Approval::Implicit),
        Some([2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]) => Ok(Approval::Explicit),
        Some([3, 0, 0, 0, ..]) => Ok(Approval::Disabled),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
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
    edit_access: REG_SAM_FLAGS,
}

impl Location {
    fn perform(
        self,
        previous: &mut Option<Snapshot>,
        action: StartupAction,
        expected: io::Result<Vec<u8>>,
        permission: impl Fn() -> io::Result<Approval>,
    ) -> StartupResult {
        use Registration::*;
        use StartupResult::*;

        let last = previous.take();
        let Ok(command) = expected else {
            return Observed(Unreadable);
        };
        let attempt = last.as_ref().and_then(|seen| {
            let target = match (action, seen.state) {
                (StartupAction::Enable, Absent) => Enabled,
                (StartupAction::Disable, Enabled) => Absent,
                _ => return None,
            };
            if seen.command != command {
                return None;
            }
            let approval = seen.approval?;
            let result = self.change(&command, target == Enabled, || {
                permission().ok() == Some(approval)
            });
            Some((target, result))
        });

        // Even a failed write may race a different install or a Windows edit.
        // Only an unchanged, verified destination can offer another attempt.
        let entry = self.entry(&command);
        let approval = permission().ok();
        let state = match (entry, approval) {
            (Ok(Entry::Foreign), _) => Foreign,
            (Ok(Entry::Owned), Some(Approval::Disabled)) => Disabled,
            (Ok(Entry::Missing), Some(Approval::Disabled)) => Blocked,
            (Ok(Entry::Owned), Some(_)) => Enabled,
            (Ok(Entry::Missing), Some(_)) => Absent,
            _ => Unreadable,
        };
        let unchanged = last.as_ref().is_some_and(|seen| seen.approval == approval);
        *previous = Some(Snapshot {
            command,
            state,
            approval,
        });
        match attempt {
            Some((target, Ok(true))) if state == target && unchanged => Applied(state),
            Some((_, Err(_))) if *previous == last => Denied(state),
            _ => Observed(state),
        }
    }

    fn entry(self, expected: &[u8]) -> io::Result<Entry> {
        let mut key = HKEY::default();
        // SAFETY: The root is valid and the static subkey is nonempty. This call
        // borrows the output slot and transfers a new key only on success.
        let status =
            unsafe { RegOpenKeyExW(self.root, self.path, None, KEY_QUERY_VALUE, &mut key) };
        if missing(status) {
            return Ok(Entry::Missing);
        }
        status.ok()?;
        let key = DropGuard::new(key, close_key);

        entry(*key, expected)
    }

    /// False means the observed precondition no longer holds, even if the
    /// next read happens to show the requested state.
    fn change(
        self,
        expected: &[u8],
        enabled: bool,
        still_permitted: impl FnOnce() -> bool,
    ) -> io::Result<bool> {
        // Keep ownership validation and mutation in the same registry transaction.
        // Closing the last handle rolls back any early return before commit.
        // SAFETY: Null optional arguments select a noninheritable, private transaction.
        // Transfer its sole successful handle to OwnedHandle immediately.
        let transaction = unsafe {
            let raw = CreateTransaction(ptr::null_mut(), ptr::null_mut(), 0, 0, 0, 2000, None)?;
            OwnedHandle::from_raw_handle(raw.0)
        };
        let handle = HANDLE(transaction.as_raw_handle());
        let access = self.edit_access;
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
            return Ok(false);
        }
        status.ok()?;
        let key = DropGuard::new(key, close_key);

        let current = entry(*key, expected)?;
        if !still_permitted() {
            return Ok(false);
        }
        match (enabled, current) {
            (true, Entry::Missing) => {
                // SAFETY: The key is live and the quoted REG_SZ includes its NUL terminator.
                unsafe { RegSetValueExW(*key, NAME, None, REG_SZ, Some(expected)).ok()? };
            }
            (false, Entry::Owned) => {
                // SAFETY: Only this exact named value matched inside the transaction.
                unsafe { RegDeleteValueW(*key, NAME).ok()? };
            }
            _ => return Ok(false),
        }

        drop(key);
        // SAFETY: The transaction is still owned and has not already been committed.
        unsafe { CommitTransaction(handle)? };
        Ok(true)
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
        KEY_ALL_ACCESS, REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY, RRF_RT_REG_SZ,
        RegCreateKeyExW, RegDeleteKeyW,
    };
    use windows::core::HSTRING;

    use super::*;
    use Registration::*;
    use StartupAction::*;
    use StartupResult::*;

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

    fn fixture(label: &str, test: impl FnOnce(Location)) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = HSTRING::from(format!(
            r"Software\WinPromptFixture-{}-{nonce}-{label}",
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
        test(Location {
            root: *root,
            path: w!("Fixture"),
            edit_access: EDIT,
        });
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

    // Read the fixture's terminated REG_SZ independently of the ownership test.
    fn bytes(location: Location) -> Option<Vec<u8>> {
        let mut data = vec![0; (MAX_COMMAND + 1) * 2];
        let mut len = data.len() as u32;
        // SAFETY: The fixture owns the root for this call. The subkey and name
        // are static and the advertised buffer remains writable until return.
        let status = unsafe {
            RegGetValueW(
                location.root,
                location.path,
                NAME,
                RRF_RT_REG_SZ,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        if missing(status) {
            return None;
        }
        status.ok().unwrap();
        data.truncate(len as usize);
        Some(data)
    }

    #[test]
    fn denied_writes_preserve_the_fixture_until_an_explicit_retry() {
        fixture("denied", |location| {
            // Restrict only the handle used for the transaction. Windows
            // rejects the write without changing any registry permissions.
            let read_only = Location {
                edit_access: KEY_QUERY_VALUE,
                ..location
            };
            let expected = command(Path::new(r"C:\Fake\one.exe")).unwrap();
            let mut last = None;
            let mut run = |key: Location, action| {
                key.perform(&mut last, action, Ok(expected.clone()), || {
                    Ok(Approval::Implicit)
                })
            };

            assert_eq!(run(location, Check), Observed(Absent));
            let initial = bytes(location);
            assert_eq!(initial, None);
            assert_eq!(run(read_only, Enable), Denied(Absent));
            assert_eq!(bytes(location), initial);
            assert_eq!(run(location, Enable), Applied(Enabled));

            let installed = bytes(location);
            assert_eq!(installed, Some(expected.clone()));
            assert_eq!(run(read_only, Disable), Denied(Enabled));
            assert_eq!(bytes(location), installed);
            assert_eq!(run(location, Disable), Applied(Absent));
            assert_eq!(bytes(location), initial);
        });
    }

    #[test]
    fn transaction_touches_only_an_exact_registration_in_a_disposable_namespace() {
        fixture("ownership", |location| {
            let first = command(Path::new(r"C:\Old Install\win-prompt.exe")).unwrap();
            let other = command(Path::new(r"C:\Moved Install\win-prompt.exe")).unwrap();
            let mut last = None;
            let mut run = |action, path: &[u8]| {
                location.perform(&mut last, action, Ok(path.to_vec()), || {
                    Ok(Approval::Implicit)
                })
            };

            // A moved executable needs a fresh action even when both paths
            // observe an empty slot. An external removal cannot count as ours.
            assert_eq!(run(Check, &other), Observed(Absent));
            assert_eq!(run(Enable, &first), Observed(Absent));
            assert_eq!(bytes(location), None);
            assert_eq!(run(Enable, &first), Applied(Enabled));
            assert_eq!(bytes(location).as_deref(), Some(first.as_slice()));

            // After a move the old installation still owns its command. Rechecking
            // from the new path must never grant permission to replace or remove it.
            for action in [Check, Enable, Disable] {
                assert_eq!(run(action, &other), Observed(Foreign));
                assert_eq!(bytes(location).as_deref(), Some(first.as_slice()));
            }
            assert_eq!(run(Check, &first), Observed(Enabled));
            assert!(location.change(&first, false, || true).unwrap());
            assert_eq!(run(Disable, &first), Observed(Absent));

            // Another install wins the slot between observation and enable,
            // then again between a successful enable and disable.
            assert!(location.change(&other, true, || true).unwrap());
            let foreign = bytes(location);
            assert_eq!(foreign.as_deref(), Some(other.as_slice()));
            assert_eq!(run(Enable, &first), Observed(Foreign));
            assert_eq!(bytes(location), foreign);
            assert!(location.change(&other, false, || true).unwrap());
            assert_eq!(run(Check, &first), Observed(Absent));
            assert_eq!(run(Enable, &first), Applied(Enabled));
            assert!(location.change(&first, false, || true).unwrap());
            assert!(location.change(&other, true, || true).unwrap());
            assert_eq!(run(Disable, &first), Observed(Foreign));
            assert_eq!(bytes(location), foreign);
            assert_eq!(run(Check, &other), Observed(Enabled));
            assert_eq!(run(Disable, &other), Applied(Absent));
            assert_eq!(bytes(location), None);
        });
    }

    #[test]
    fn windows_decisions_are_observed_without_overriding_or_removing_a_command() {
        fixture("approval", |location| {
            let expected = command(Path::new(r"C:\Fake\one.exe")).unwrap();
            let on = Some([2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            let off = Some([3, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1]);
            let malformed = Some([255; 12]);
            let mut last = None;
            let mut run = |key: Location, action, marker| {
                key.perform(&mut last, action, Ok(expected.clone()), || explorer(marker))
            };
            let read_only = Location {
                edit_access: KEY_QUERY_VALUE,
                ..location
            };

            assert_eq!(run(location, Check, None), Observed(Absent));
            assert_eq!(run(location, Enable, off), Observed(Blocked));
            assert_eq!(run(location, Enable, None), Observed(Absent));
            assert_eq!(run(read_only, Enable, None), Denied(Absent));
            // Both markers permit startup, but the retry must respect a new decision.
            assert_eq!(run(location, Enable, on), Observed(Absent));
            assert_eq!(bytes(location), None);
            assert_eq!(run(location, Enable, on), Applied(Enabled));
            let original = bytes(location);
            assert_eq!(original, Some(expected.clone()));

            assert_eq!(run(read_only, Disable, on), Denied(Enabled));
            assert_eq!(run(location, Disable, off), Observed(Disabled));
            assert_eq!(run(location, Check, off), Observed(Disabled));
            assert_eq!(run(location, Enable, off), Observed(Disabled));
            assert_eq!(bytes(location), original);
            assert_eq!(run(location, Disable, on), Observed(Enabled));
            assert_eq!(run(location, Disable, malformed), Observed(Unreadable));
            assert_eq!(run(location, Disable, on), Observed(Enabled));
            assert_eq!(bytes(location), original);
        });
    }
}

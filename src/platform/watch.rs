//! Overlapped directory watches. Only the local worker touches I/O buffers or paths.

use std::cell::UnsafeCell;
use std::ffi::{OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use windows::Win32::Foundation::{
    ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NOTIFY_ENUM_DIR, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ACTION, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED,
    FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_NOTIFY_CHANGE,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SECURITY, FILE_NOTIFY_CHANGE_SIZE, ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CloseThreadpoolWait, CreateEventW, CreateThreadpoolWait, PTP_CALLBACK_INSTANCE, PTP_WAIT,
    ResetEvent, SetEvent, SetThreadpoolWait, WaitForThreadpoolWaitCallbacks,
};
use windows::core::HRESULT;

use super::history::{Home, ROOTS};
use super::local::{Directory, index_names};

const BUFFER_BYTES: usize = 16 * 1024;
const MAX_HINTS: usize = 128;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Changes {
    Paths(Vec<PathBuf>),
    Reconcile,
}

pub(crate) struct Watch {
    home: Home,
    wake: Arc<OwnedHandle>,
    requests: Vec<Request>,
}

impl Watch {
    /// Start after consent and before walking the inventory. No directories are created.
    pub(crate) fn start(home: &Path) -> io::Result<Self> {
        let home = Home::bind(home)?;
        let wake = Arc::new(event()?);
        let requests = Self::requests(&home, &wake)?;

        Ok(Self {
            home,
            wake,
            requests,
        })
    }

    fn requests(home: &Home, wake: &Arc<OwnedHandle>) -> io::Result<Vec<Request>> {
        // Only watch direct directory-name changes in the home. This catches missing/replaced
        // roots without waking the local worker on unrelated authentication or app-server writes.
        let mut requests = vec![Request::new(home, home.path(), true, wake.clone())?];
        for name in ROOTS {
            let path = home.path().join(name);
            match Request::new(home, &path, false, wake.clone()) {
                Ok(request) => requests.push(request),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }

        Ok(requests)
    }

    pub(crate) fn handle(&self) -> BorrowedHandle<'_> {
        self.wake.as_handle()
    }

    /// Drain at most one completion per directory. An error calls for fallback reconciliation.
    pub(crate) fn drain(&mut self) -> io::Result<Changes> {
        // Reset first so a completion racing with the loop always leaves a wakeup behind.
        // SAFETY: this worker owns the live manual-reset event through the whole call.
        unsafe { ResetEvent(HANDLE(self.wake.as_raw_handle())) }?;
        self.home.check()?;

        let mut hints = Vec::new();
        let mut rebuild = false;
        let mut reconcile = false;
        for request in &mut self.requests {
            match request.completed(&mut hints) {
                Ok(None) => continue,
                Ok(Some(complete)) => {
                    if !complete {
                        reconcile = true;
                        rebuild |= request.parent;
                    }
                }
                Err(error) if request.parent => return Err(error),
                Err(_) => {
                    rebuild = true;
                    continue;
                }
            }

            if !rebuild {
                request.arm()?;
            }
        }

        if rebuild {
            // A deleted directory can be pending final removal until its last handle closes.
            self.requests.clear();
            self.requests = Self::requests(&self.home, &self.wake)?;
        }

        if rebuild || reconcile {
            Ok(Changes::Reconcile)
        } else {
            Ok(Changes::Paths(hints))
        }
    }
}

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: no name or inheritable attributes. Success transfers the new event exactly once.
    let handle = unsafe { CreateEventW(None, true, false, None) }?;
    // SAFETY: CreateEventW succeeded and no other owner closes this kernel handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

unsafe extern "system" fn wake_worker(
    _: PTP_CALLBACK_INSTANCE,
    context: *mut c_void,
    _: PTP_WAIT,
    _: u32,
) {
    // SAFETY: context is an event handle retained by Request until all callbacks have returned.
    // The callback neither dereferences Rust state nor performs any fallible allocation.
    let _ = unsafe { SetEvent(HANDLE(context)) };
}

struct Request {
    path: PathBuf,
    parent: bool,
    _wake: Arc<OwnedHandle>,
    wait: PTP_WAIT,
    read: DirectoryRead,
}

impl Request {
    fn new(home: &Home, path: &Path, parent: bool, wake: Arc<OwnedHandle>) -> io::Result<Self> {
        let read = DirectoryRead::new(home.watch_directory(path)?)?;
        // SAFETY: the callback takes only the shared kernel handle. Drop joins it before release.
        let wait =
            unsafe { CreateThreadpoolWait(Some(wake_worker), Some(wake.as_raw_handle()), None) }?;
        let mut request = Self {
            path: path.to_owned(),
            parent,
            _wake: wake,
            wait,
            read,
        };
        request.arm()?;

        Ok(request)
    }

    fn arm(&mut self) -> io::Result<()> {
        let filter = if self.parent {
            FILE_NOTIFY_CHANGE_DIR_NAME
        } else {
            FILE_NOTIFY_CHANGE_DIR_NAME
                | FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_SIZE
                | FILE_NOTIFY_CHANGE_LAST_WRITE
        };
        self.read.arm(!self.parent, filter)?;

        let ready = HANDLE(self.read.ready.as_raw_handle());
        // SAFETY: the registration and unique event are live. A synchronous completion has
        // already signaled this manual-reset event and will also dispatch the callback.
        unsafe { SetThreadpoolWait(self.wait, Some(ready), None) };
        Ok(())
    }

    fn completed(&mut self, hints: &mut Vec<PathBuf>) -> io::Result<Option<bool>> {
        Ok(self
            .read
            .completed()?
            .map(|bytes| decode(&self.path, self.parent, bytes, hints)))
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        // SAFETY: detach and join all callbacks before either event or the read is dropped.
        unsafe {
            SetThreadpoolWait(self.wait, None, None);
            WaitForThreadpoolWaitCallbacks(self.wait, true);
            CloseThreadpoolWait(self.wait);
        }
    }
}

/// One private directory needs just its I/O event, without a thread-pool wait.
pub(crate) struct SettingsWatch(DirectoryRead);

impl SettingsWatch {
    pub(crate) fn start(directory: &Directory) -> io::Result<Self> {
        let mut watch = Self(DirectoryRead::new(directory.settings_directory()?)?);
        watch.arm()?;
        Ok(watch)
    }

    fn arm(&mut self) -> io::Result<()> {
        self.0.arm(
            false,
            FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_LAST_WRITE
                | FILE_NOTIFY_CHANGE_SIZE
                | FILE_NOTIFY_CHANGE_SECURITY,
        )
    }

    pub(crate) fn handle(&self) -> BorrowedHandle<'_> {
        self.0.ready.as_handle()
    }

    /// Never infer permission from a notification. Overflow and ambiguous
    /// names request the same bounded recheck as a settings edit.
    pub(crate) fn changed(&mut self) -> io::Result<bool> {
        let Some(bytes) = self.0.completed()? else {
            return Ok(false);
        };
        let changed = changes_settings(bytes);
        self.arm()?;
        Ok(changed)
    }
}

fn changes_settings(bytes: &[u8]) -> bool {
    // Skip only known SQLite traffic, without allocating a path per journal
    // write. A short name or any other spelling may refer to settings.json.
    !records(bytes, |action, name| {
        matches!(
            action,
            FILE_ACTION_ADDED
                | FILE_ACTION_MODIFIED
                | FILE_ACTION_REMOVED
                | FILE_ACTION_RENAMED_NEW_NAME
                | FILE_ACTION_RENAMED_OLD_NAME
        ) && index_names().any(|known| {
            known.len() == name.len()
                && known
                    .encode_utf16()
                    .eq(name.iter().copied().map(u16::from_le_bytes))
        })
    })
}

struct DirectoryRead {
    directory: File,
    ready: OwnedHandle,
    // Both allocations stay fixed and exclusively owned by Windows while the read is pending.
    overlapped: Box<UnsafeCell<OVERLAPPED>>,
    buffer: Box<UnsafeCell<[u32; BUFFER_BYTES / 4]>>,
    pending: bool,
}

impl DirectoryRead {
    fn new(directory: File) -> io::Result<Self> {
        Ok(Self {
            directory,
            ready: event()?,
            overlapped: Box::new(UnsafeCell::new(OVERLAPPED::default())),
            buffer: Box::new(UnsafeCell::new([0; BUFFER_BYTES / 4])),
            pending: false,
        })
    }

    fn arm(&mut self, subtree: bool, filter: FILE_NOTIFY_CHANGE) -> io::Result<()> {
        if self.pending {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let ready = HANDLE(self.ready.as_raw_handle());

        // SAFETY: there is no outstanding read here. Both allocations remain live, DWORD-aligned
        // and untouched until GetOverlappedResult observes completion, including cancellation.
        let result = unsafe {
            ResetEvent(ready)?;
            *self.overlapped.get() = OVERLAPPED {
                hEvent: ready,
                ..OVERLAPPED::default()
            };
            ReadDirectoryChangesW(
                HANDLE(self.directory.as_raw_handle()),
                self.buffer.get().cast(),
                BUFFER_BYTES as u32,
                subtree,
                filter,
                None,
                Some(self.overlapped.get()),
                None,
            )
        };
        if let Err(error) = result
            && error.code() != HRESULT::from_win32(ERROR_IO_PENDING.0)
        {
            return Err(error.into());
        }

        self.pending = true;
        Ok(())
    }

    fn completed(&mut self) -> io::Result<Option<&[u8]>> {
        if !self.pending {
            return Err(io::ErrorKind::BrokenPipe.into());
        }

        let mut length = 0;
        // SAFETY: this exact OVERLAPPED belongs to the one pending read on the live directory.
        let result = unsafe {
            GetOverlappedResult(
                HANDLE(self.directory.as_raw_handle()),
                self.overlapped.get(),
                &mut length,
                false,
            )
        };
        if let Err(error) = result {
            if error.code() == HRESULT::from_win32(ERROR_IO_INCOMPLETE.0) {
                return Ok(None);
            }

            self.pending = false;
            if error.code() == HRESULT::from_win32(ERROR_NOTIFY_ENUM_DIR.0) {
                return Ok(Some(&[]));
            }
            return Err(error.into());
        }

        self.pending = false;
        if length as usize > BUFFER_BYTES {
            return Ok(Some(&[]));
        }

        // SAFETY: the operation finished and the checked count fits the initialized allocation.
        // This slice is consumed synchronously, before the next arm.
        let bytes =
            unsafe { std::slice::from_raw_parts(self.buffer.get().cast(), length as usize) };
        Ok(Some(bytes))
    }
}

impl Drop for DirectoryRead {
    fn drop(&mut self) {
        // SAFETY: cancel our specific I/O and wait for its terminal status before freeing
        // either I/O allocation. The directory handle remains live through completion.
        // A failed cancellation can mean the operation already completed, so still wait for it.
        unsafe {
            if self.pending {
                let handle = HANDLE(self.directory.as_raw_handle());
                let _ = CancelIoEx(handle, Some(self.overlapped.get()));
                let mut transferred = 0;
                let _ = GetOverlappedResult(handle, self.overlapped.get(), &mut transferred, true);
            }
        }
    }
}

/// A zero transfer, malformed record or rejected entry requests reconciliation.
fn records(mut bytes: &[u8], mut accept: impl FnMut(FILE_ACTION, &[[u8; 2]]) -> bool) -> bool {
    loop {
        let Some(header) = bytes.first_chunk::<12>() else {
            return false;
        };

        let number =
            |i| u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]);
        let next = number(0) as usize;
        let action = FILE_ACTION(number(4));
        let size = number(8) as usize;
        if size == 0 || !size.is_multiple_of(2) || size > bytes.len() - 12 {
            return false;
        }

        if !accept(action, bytes[12..12 + size].as_chunks::<2>().0) {
            return false;
        }

        if next == 0 {
            return true;
        }
        if !next.is_multiple_of(4) || next < 12 + size || next > bytes.len() {
            return false;
        }
        bytes = &bytes[next..];
    }
}

fn decode(root: &Path, parent: bool, bytes: &[u8], hints: &mut Vec<PathBuf>) -> bool {
    records(bytes, |action, encoded| {
        let name: Vec<_> = encoded.iter().copied().map(u16::from_le_bytes).collect();
        if name.contains(&0) || name.contains(&(b':' as u16)) {
            return false;
        }

        let relative = PathBuf::from(OsString::from_wide(&name));
        if !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return false;
        }

        if parent {
            if ROOTS
                .iter()
                .any(|name| relative.as_os_str().eq_ignore_ascii_case(name))
            {
                return false;
            }
        } else if relative.extension().is_none() {
            return false;
        } else if relative
            .extension()
            .is_some_and(|ext| ext == "jsonl" || ext == "zst")
        {
            match action {
                FILE_ACTION_ADDED | FILE_ACTION_MODIFIED | FILE_ACTION_RENAMED_NEW_NAME => {
                    let path = root.join(relative);
                    if !hints.contains(&path) {
                        if hints.len() == MAX_HINTS {
                            return false;
                        }
                        hints.push(path);
                    }
                }
                FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME => return false,
                _ => return false,
            }
        }

        true
    })
}

#[cfg(test)]
#[path = "../../tests/support/history_benchmark.rs"]
mod benchmark;

#[cfg(test)]
pub(crate) use benchmark::handles;

#[cfg(test)]
mod tests;

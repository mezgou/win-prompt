use std::mem::DropGuard;
use std::ptr;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessHandleCount, GetProcessTimes,
};

#[derive(Clone, Copy)]
pub(super) struct Snapshot {
    pub(super) at: Instant,
    pub(super) cpu_ticks: u128,
    pub(super) private_resident: usize,
    pub(super) private_commit: usize,
    pub(super) handles: u32,
    pub(super) threads: u32,
}

impl Snapshot {
    pub(super) fn current() -> Self {
        // SAFETY: The current process pseudo-handle stays valid and needs no close.
        let handle = unsafe { GetCurrentProcess() };
        Self::read(handle, std::process::id())
    }

    pub(super) fn read(handle: HANDLE, pid: u32) -> Self {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let bytes = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        let mut memory = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: bytes,
            ..Default::default()
        };
        let mut handles = 0;

        // SAFETY: The caller retains its process handle. Windows writes only to the
        // live stack outputs. EX2 extends the base structure and receives its full byte size.
        let at = unsafe {
            GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user).unwrap();
            let at = Instant::now();
            GetProcessMemoryInfo(handle, ptr::from_mut(&mut memory).cast(), bytes).unwrap();
            GetProcessHandleCount(handle, &mut handles).unwrap();
            at
        };
        assert_eq!(memory.cb, bytes, "private working set unavailable");
        assert!(memory.PrivateWorkingSetSize <= memory.WorkingSetSize);

        Self {
            at,
            cpu_ticks: ticks(kernel) + ticks(user),
            private_resident: memory.PrivateWorkingSetSize,
            private_commit: memory.PrivateUsage,
            handles,
            threads: thread_count(pid),
        }
    }

    pub(super) fn elapsed(self, previous: Self) -> Duration {
        self.at.duration_since(previous.at)
    }

    pub(super) fn cpu_percent(self, previous: Self) -> f64 {
        // Kernel and user time are summed over all threads, in 100 ns units.
        let ticks = self.cpu_ticks.checked_sub(previous.cpu_ticks).unwrap();
        ticks as f64 / 100_000.0 / self.elapsed(previous).as_secs_f64()
    }

    pub(super) fn report(self, fixture: &str, run: usize, stage: &str) {
        println!(
            "fixture={fixture} run={run} stage={stage} private_ws_bytes={} \
             private_commit_bytes={} handles={} threads={}",
            self.private_resident, self.private_commit, self.handles, self.threads,
        );
    }
}

pub(super) fn ticks(time: FILETIME) -> u128 {
    u128::from(time.dwHighDateTime) << 32 | u128::from(time.dwLowDateTime)
}

fn thread_count(pid: u32) -> u32 {
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut count = 0;

    // SAFETY: This thread owns the snapshot until enumeration completes, closes it
    // exactly once and only keeps a count for the selected process.
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).unwrap();
        let snapshot = DropGuard::new(handle, |handle| {
            let _ = CloseHandle(handle);
        });
        Thread32First(*snapshot, &mut entry).unwrap();
        loop {
            count += u32::from(entry.th32OwnerProcessID == pid);
            if let Err(error) = Thread32Next(*snapshot, &mut entry) {
                assert_eq!(error.code(), ERROR_NO_MORE_FILES.to_hresult());
                break;
            }
        }
    }

    assert!(count > 0, "missing measured process");
    count
}

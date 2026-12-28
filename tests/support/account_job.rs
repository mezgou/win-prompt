//! Windows counters for the opt-in signed-out account workload.
//! The observer owns a job containing the worker and the whole CLI tree.

use std::env;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::Path;
use std::process::Command;
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject,
};
use windows::Win32::System::Threading::WaitForSingleObject;

use crate::platform::process::{Cli, Invocation, Launch, Process, configure, job, neutral_command};

pub(crate) const WORKER: &str = "WINPROMPT_TEST_ACCOUNT_WORKER";

pub(crate) fn launch_worker(home: &Path, test: &str) -> Launch {
    // Only the harness resolves the installed image with the host's known
    // folders. The CLI itself always gets the disposable profile below.
    let mut command = neutral_command(&env::current_exe().unwrap(), home).unwrap();
    let scratch = home.parent().unwrap().join(r"profile\AppData\Local\Temp");
    command.env("TEMP", &scratch).env("TMP", scratch);
    command.env(WORKER, test).args([
        "--ignored",
        "--exact",
        "--nocapture",
        "--test-threads=1",
        test,
    ]);
    job::spawn(command).unwrap()
}

/// One cumulative CLI job nested beneath the test worker. Every launch still
/// gets its own kill-on-close leaf job, with no extra handle delaying cleanup.
pub(crate) struct CliTree(OwnedHandle);

impl CliTree {
    pub(crate) fn new() -> Self {
        Self(job::create_job().unwrap())
    }

    pub(crate) fn launch(&self, cli: &Cli, home: &Path, invocation: Invocation) -> Launch {
        let profile = home.parent().unwrap().join("profile");
        let mut command = configure(
            Command::new(&cli.path),
            home,
            &profile,
            &profile.join(r"AppData\Local"),
            &profile.join(r"AppData\Roaming"),
        )
        .unwrap();
        invocation.apply(&mut command);

        job::launch(command, |leaf, child| {
            let child = HANDLE(child.as_raw_handle());
            // SAFETY: All three handles have live owners. The launcher keeps
            // this child suspended until both assignments have succeeded.
            unsafe {
                AssignProcessToJobObject(HANDLE(self.0.as_raw_handle()), child)?;
                AssignProcessToJobObject(HANDLE(leaf.as_raw_handle()), child)?;
            }
            Ok(())
        })
        .unwrap()
    }

    pub(crate) fn totals(&self) -> Totals {
        finished(&self.0)
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Totals {
    pub(crate) processes: u32,
    pub(crate) cpu_ticks: u128,
    pub(crate) peak_bytes: usize,
}

pub(crate) fn wait_for_exit(process: &Process, timeout: Duration) -> Option<Totals> {
    let ms = u32::try_from(timeout.as_millis()).unwrap();
    let child = HANDLE(process.child.as_raw_handle());
    // SAFETY: The caller holds this worker's Process during the bounded wait.
    if unsafe { WaitForSingleObject(child, ms) } != WAIT_OBJECT_0 {
        return None;
    }

    Some(finished(process.job.as_ref().unwrap()))
}

fn finished(job: &OwnedHandle) -> Totals {
    let handle = HANDLE(job.as_raw_handle());
    let start = Instant::now();
    let mut counts = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    loop {
        // SAFETY: The job owner is live during the synchronous query. The output
        // corresponds to the accounting class and is read only on success.
        unsafe {
            QueryInformationJobObject(
                Some(handle),
                JobObjectBasicAccountingInformation,
                ptr::from_mut(&mut counts).cast(),
                size_of_val(&counts) as u32,
                None,
            )
            .unwrap();
        }
        if counts.ActiveProcesses == 0 {
            break;
        }

        // A console host can exit just after its direct client. Bound this
        // final verification independently of the graceful shutdown deadline.
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "a process remained"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // SAFETY: The job remains owned after its processes exit. Read the kernel's
    // joint peak with the matching output type and size.
    unsafe {
        QueryInformationJobObject(
            Some(handle),
            JobObjectExtendedLimitInformation,
            ptr::from_mut(&mut limits).cast(),
            size_of_val(&limits) as u32,
            None,
        )
        .unwrap();
    }
    assert!(counts.TotalProcesses > 0 && limits.PeakJobMemoryUsed > 0);

    Totals {
        processes: counts.TotalProcesses,
        cpu_ticks: u128::try_from(counts.TotalUserTime).unwrap()
            + u128::try_from(counts.TotalKernelTime).unwrap(),
        peak_bytes: limits.PeakJobMemoryUsed,
    }
}

//! The direct child cannot run user-mode code before entering its private job.

use std::io;
use std::mem::DropGuard;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::{ChildExt, CommandExt};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::ptr;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_LIMIT_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, ResumeThread, WaitForSingleObject,
};

pub(crate) struct Launch {
    pub(crate) process: Process,
    pub(crate) input: ChildStdin,
    pub(crate) output: ChildStdout,
    pub(crate) errors: ChildStderr,
}

pub(crate) struct Process {
    job: Option<OwnedHandle>,
    child: Child,
}

impl Process {
    /// Give stdin EOF a bounded chance to end the direct child before closing the job.
    pub(crate) fn finish(mut self, grace: Duration) -> bool {
        let timeout = grace.as_millis().min(u128::from(u32::MAX - 1)) as u32;

        // SAFETY: The child owns the waited handle for this synchronous worker-only call.
        let status = unsafe { WaitForSingleObject(HANDLE(self.child.as_raw_handle()), timeout) };
        status == WAIT_OBJECT_0 && self.child.wait().is_ok_and(|status| status.success())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Descendants can outlive the direct process and hold the other pipe ends.
        drop(self.job.take());
        let _ = self.child.wait();
    }
}

pub(super) fn spawn(command: Command) -> io::Result<Launch> {
    launch(command, |job, child| {
        // SAFETY: Both owners are live. The child was created suspended by this call.
        unsafe {
            AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))?;
        }
        Ok(())
    })
}

fn launch(
    mut command: Command,
    assign: impl FnOnce(&OwnedHandle, &Child) -> io::Result<()>,
) -> io::Result<Launch> {
    let job = create_job()?;
    let child = command
        .creation_flags((CREATE_NO_WINDOW | CREATE_SUSPENDED).0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut child = DropGuard::new(child, |mut child| {
        let _ = child.kill();
        let _ = child.wait();
    });

    assign(&job, &child)?;
    let input = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let output = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let errors = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let thread = HANDLE(child.main_thread_handle().as_raw_handle());

    // SAFETY: This thread is borrowed from the live child and has not been resumed.
    if unsafe { ResumeThread(thread) } != 1 {
        return Err(io::Error::last_os_error());
    }

    Ok(Launch {
        process: Process {
            job: Some(job),
            child: DropGuard::dismiss(child),
        },
        input,
        output,
        errors,
    })
}

fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: Null security attributes create a non-inheritable handle. The job
    // has no name. Immediately take sole ownership of the successful result.
    let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, None)?.0) };
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            ..Default::default()
        },
        ..Default::default()
    };

    // SAFETY: The class, pointer and length describe the same live limits structure.
    unsafe {
        SetInformationJobObject(
            HANDLE(job.as_raw_handle()),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )?;
    }
    Ok(job)
}

#[cfg(test)]
#[path = "../../../tests/support/account_resources.rs"]
pub(crate) mod resources;

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsHandle;

    use super::*;

    #[test]
    fn assignment_failure_reaps_the_still_suspended_child() {
        let mut witness = None;
        let command = Command::new(std::env::current_exe().unwrap());

        let result = launch(command, |_, child| {
            witness = Some(child.as_handle().try_clone_to_owned()?);
            Err(io::ErrorKind::PermissionDenied.into())
        });

        assert!(result.is_err());
        let handle = witness.unwrap();
        // SAFETY: This independent process handle remains open until the test ends.
        let status = unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) };
        assert_eq!(status, WAIT_OBJECT_0);
    }
}

//! Test-only process observations. Every retained handle refers to a child we launched.

#[path = "account_job.rs"]
pub(crate) mod activity;

#[path = "metrics.rs"]
mod metrics;

use std::os::windows::io::{AsHandle, AsRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Memory::{GetProcessHeap, HEAP_SUMMARY, HeapSummary};
use windows::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, WaitForSingleObject};

use super::Process;
use metrics::Snapshot;

pub(crate) struct Witness(OwnedHandle);

impl Witness {
    pub(crate) fn new(process: &Process) -> Self {
        Self(process.child.as_handle().try_clone_to_owned().unwrap())
    }

    /// The caller has dropped the connection, including its job and all pipe helpers.
    pub(crate) fn clean_exit(self) -> u128 {
        self.clean_exit_within(Duration::ZERO)
    }

    /// Wait only for this owned process, without closing either pipe locally.
    pub(crate) fn clean_exit_within(self, timeout: Duration) -> u128 {
        let ms = u32::try_from(timeout.as_millis()).unwrap();
        let handle = HANDLE(self.0.as_raw_handle());
        let mut code = 0;
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();

        // SAFETY: This duplicate handle stays open throughout the observations.
        // All outputs are initialized locals. Check exit before reading the counters.
        unsafe {
            assert_eq!(WaitForSingleObject(handle, ms), WAIT_OBJECT_0);
            GetExitCodeProcess(handle, &mut code).unwrap();
            GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user).unwrap();
        }

        assert_eq!(code, 0, "peer failed or was terminated");
        metrics::ticks(kernel) + metrics::ticks(user)
    }
}

// A heap can commit more pages without retaining more live allocations. Report both
// for the host's default heap alongside the independent process-wide growth checks.
fn report_host(snapshot: Snapshot, run: usize, stage: &str) {
    let mut heap = HEAP_SUMMARY {
        cb: size_of::<HEAP_SUMMARY>() as u32,
        ..Default::default()
    };
    // SAFETY: The current process owns the borrowed heap. The sized output lives
    // on this thread's stack and is read only after the synchronous call succeeds.
    unsafe {
        let handle = GetProcessHeap().unwrap();
        assert!(HeapSummary(handle, 0, &mut heap).as_bool());
    }

    snapshot.report("account", run, stage);
    println!(
        "fixture=account run={run} heap_allocated_bytes={} heap_committed_bytes={}",
        heap.cbAllocated, heap.cbCommitted,
    );
}

pub(crate) fn measure(mut refresh: impl FnMut() -> u128) {
    if cfg!(debug_assertions) {
        panic!("run this test with --release and --test-threads=1");
    }

    let mut samples = [0.0; 100];
    let mut commits = [0; 5];
    let mut residents = [0; 5];
    for _ in 0..samples.len() {
        refresh();
    }
    report_host(Snapshot::current(), 0, "warmup");
    let baseline = Snapshot::current();

    for run in 0..commits.len() {
        let before = Snapshot::current();
        let mut child_ticks = 0;
        for elapsed in &mut samples {
            let start = Instant::now();
            child_ticks += refresh();
            *elapsed = start.elapsed().as_secs_f64() * 1_000.0;
        }
        let after = Snapshot::current();

        samples.sort_unstable_by(f64::total_cmp);
        println!(
            "fixture=account run={} n={} median_ms={:.3} p95_ms={:.3} worst_ms={:.3} \
             wall_s={:.3} host_one_core_pct={:.3} peer_cpu_ms={:.3}",
            run + 1,
            samples.len(),
            samples[49].midpoint(samples[50]),
            samples[94],
            samples[99],
            after.elapsed(before).as_secs_f64(),
            after.cpu_percent(before),
            child_ticks as f64 / 10_000.0,
        );
        report_host(after, run + 1, "reaped");

        assert!(after.handles <= baseline.handles, "retained handles");
        assert!(after.threads <= baseline.threads, "retained threads");
        commits[run] = after.private_commit;
        residents[run] = after.private_resident;
    }

    // Reject uninterrupted private memory growth across all five measured batches.
    // Preserve every sample for inspection, including allocator fluctuations.
    assert!(!commits.windows(2).all(|pair| pair[1] > pair[0]));
    assert!(!residents.windows(2).all(|pair| pair[1] > pair[0]));
}

#[path = "response_native.rs"]
pub(crate) mod response;

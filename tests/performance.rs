//! Select one workload on a dedicated, unlocked Windows 11 desktop with Explorer.
//!
//! ```powershell
//! cargo test --release --locked --test performance sample_smoke -- `
//!     --ignored --exact --nocapture --test-threads=1
//! ```
//!
//! Use sample_transition_smoke for 20 settled pairs on the standard sample.
//! Allow about 22 minutes for sample_transitions. Defer sample_idle (100 minutes) until
//! the owner schedules it. Keep display settings, foreground and pointer position fixed.
//! For performance measurements, record the candidate, OS, monitor scale and refresh,
//! power mode, GPU driver and background with each run. Repeat with moving content.
//!
//! The sample never opens an account or a history index. These observations cover the
//! WinPrompt process only. Tray readiness requires Explorer and a message reply. Idle
//! checks visibility at both endpoints. Geometry changes are latency proxies. Use WPR/WPA for first
//! changed frames, compositor work, wakeups, graphics submissions and visual lifetimes.
//! Test slow CLI, refresh bursts, import contention and indexed memory separately.

#[path = "support/metrics.rs"]
mod metrics;
#[path = "support/sample.rs"]
mod sample;

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;

use metrics::{Snapshot, ticks};
use sample::Sample;

const RUNS: usize = 5;
const SETTLE: Duration = Duration::from_secs(3);
const IDLE: Duration = Duration::from_secs(600);

fn release_session() -> MutexGuard<'static, ()> {
    static DESKTOP: Mutex<()> = Mutex::new(());

    if cfg!(debug_assertions) {
        panic!("run the performance tests with --release");
    }
    let guard = DESKTOP.lock().unwrap_or_else(|error| error.into_inner());
    println!(
        "version={} arch={} sample=standard",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    );
    guard
}

#[derive(Debug, PartialEq)]
struct Distribution {
    median: f64,
    p95: f64,
    worst: f64,
}

fn distribution(values: &[f64]) -> Distribution {
    assert!(!values.is_empty() && values.iter().all(|value| value.is_finite()));
    let mut sorted = values.to_vec();
    sorted.sort_unstable_by(f64::total_cmp);

    let n = sorted.len();
    let middle = n / 2;
    let median = if n.is_multiple_of(2) {
        sorted[middle - 1].midpoint(sorted[middle])
    } else {
        sorted[middle]
    };

    Distribution {
        median,
        p95: sorted[(95 * n).div_ceil(100) - 1],
        worst: sorted[n - 1],
    }
}

fn report(fixture: &str, metric: &str, samples: &[f64]) -> Distribution {
    let stats = distribution(samples);
    println!(
        "fixture={fixture} metric={metric} n={} median={:.6} p95={:.6} worst={:.6}",
        samples.len(),
        stats.median,
        stats.p95,
        stats.worst,
    );
    stats
}

#[test]
fn median_and_nearest_rank_p95_use_the_full_sample() {
    let reversed: Vec<_> = (1..=100).rev().map(f64::from).collect();

    assert_eq!(
        distribution(&reversed),
        Distribution {
            median: 50.5,
            p95: 95.0,
            worst: 100.0
        }
    );
    assert_eq!(distribution(&[0.0, 3.0, 2.0, 4.0, 1.0]).median, 2.0);
    assert_eq!(distribution(&[2.0]).p95, 2.0);
}

// The account harness also imports metrics.rs. Register its checks in this target only.
#[test]
fn one_core_and_double_core_time_have_distinct_percentages() {
    let base = Snapshot {
        at: Instant::now(),
        cpu_ticks: 10,
        private_resident: 0,
        private_commit: 0,
        handles: 0,
        threads: 1,
    };
    let one = Snapshot {
        at: base.at + Duration::from_secs(2),
        cpu_ticks: base.cpu_ticks + 20_000_000,
        ..base
    };
    let two = Snapshot {
        cpu_ticks: base.cpu_ticks + 40_000_000,
        ..one
    };

    assert_eq!(one.cpu_percent(base), 100.0);
    assert_eq!(two.cpu_percent(base), 200.0);
    assert_eq!(
        ticks(FILETIME {
            dwHighDateTime: 1,
            dwLowDateTime: 1
        }),
        4_294_967_297
    );
}

#[test]
fn observes_real_counters_on_this_test_process() {
    let before = Snapshot::current();
    let after = Snapshot::current();

    assert!(after.private_resident > 0);
    assert!(after.private_commit > 0);
    assert!(after.handles > 0 && after.threads > 0);
    assert!(after.cpu_percent(before).is_finite());
}

#[test]
#[ignore = "short release smoke on an interactive Windows 11 desktop"]
fn sample_smoke() {
    let _session = release_session();
    for (fixture, hidden) in [("visible", false), ("hidden", true)] {
        let sample = Sample::launch(hidden);
        sample.wait(SETTLE);
        let before = sample.snapshot();
        sample.wait(Duration::from_secs(5));
        let after = sample.snapshot();
        assert_eq!(sample.bounds().is_none(), hidden);
        println!(
            "smoke={fixture} tray_ms={:.3} elapsed_s={:.3} cpu_one_core_pct={:.6}",
            sample.tray_ms,
            after.elapsed(before).as_secs_f64(),
            after.cpu_percent(before),
        );
        after.report(fixture, 1, "smoke");
        sample.close();
    }
}

#[test]
#[ignore = "short release transition check on an interactive Windows 11 desktop with Explorer"]
fn sample_transition_smoke() {
    const PAIRS: usize = 20;

    let _session = release_session();
    let start = Instant::now();
    let sample = Sample::launch(false);
    let compact = sample.compact();
    let mut first_expanded = None;

    for pair in 1..=PAIRS {
        sample.transition(true);
        let expanded = sample.bounds().expect("expected visible Expanded sample");
        if let Some(expected) = first_expanded {
            assert_eq!(expanded, expected, "Expanded drift on pair {pair}");
        } else {
            assert!(
                expanded.bottom - expanded.top > expanded.right - expanded.left,
                "expected Expanded geometry, got {expanded:?}"
            );
            assert_eq!(
                (expanded.right, expanded.bottom),
                (compact.right, compact.bottom),
                "Expanded anchor drift"
            );
            first_expanded = Some(expanded);
        }

        sample.transition(false);
        assert_eq!(
            sample.bounds(),
            Some(compact),
            "Compact drift on pair {pair}"
        );
    }

    sample.close();
    println!(
        "transition_smoke pairs={PAIRS} elapsed_s={:.3}",
        start.elapsed().as_secs_f64()
    );
}

#[test]
#[ignore = "rapid exits on an interactive Windows 11 desktop with Explorer"]
fn sample_exit_after_resize() {
    let _session = release_session();
    for delay_ms in [0, 1, 5, 10, 16, 25].repeat(2) {
        let sample = Sample::launch(false);
        sample.resize(true);
        sample.resize(false);

        // Close before the usual settling delay, at different points in a frame.
        sample.wait(Duration::from_millis(delay_ms));
        sample.close();
    }
}

#[test]
#[ignore = "dedicated Windows 11 desktop, release build, about 100 minutes"]
fn sample_idle() {
    let _session = release_session();
    let mut launch_worst = 0.0_f64;
    let mut visible_cpu_worst = 0.0;

    for (fixture, hidden) in [("visible", false), ("hidden", true)] {
        let warmup = Sample::launch(hidden);
        println!("fixture={fixture} warmup_tray_ms={:.3}", warmup.tray_ms);
        warmup.wait(SETTLE);
        warmup.close();

        let mut launches = Vec::new();
        let mut cpu = Vec::new();
        let mut resident = Vec::new();
        let mut committed = Vec::new();
        for run in 1..=RUNS {
            let sample = Sample::launch(hidden);
            launches.push(sample.tray_ms);
            sample.wait(SETTLE);
            let initial = sample.bounds();
            assert_eq!(initial.is_none(), hidden, "wrong sample visibility");

            println!(
                "fixture={fixture} run={run} measuring_idle_s={}",
                IDLE.as_secs()
            );
            let before = sample.snapshot();
            sample.wait(IDLE);
            let after = sample.snapshot();

            assert_eq!(sample.bounds(), initial, "desktop changed during idle");
            let elapsed = after.elapsed(before);
            assert!(
                elapsed >= IDLE && elapsed < IDLE + SETTLE,
                "interrupted idle window"
            );
            let percent = after.cpu_percent(before);
            cpu.push(percent);
            resident.push(after.private_resident as f64);
            committed.push(after.private_commit as f64);
            println!(
                "fixture={fixture} run={run} tray_ms={:.3} elapsed_s={:.3} \
                 cpu_one_core_pct={percent:.6}",
                sample.tray_ms,
                elapsed.as_secs_f64(),
            );
            before.report(fixture, run, "start");
            after.report(fixture, run, "end");
            sample.close();
        }

        let tray = report(fixture, "tray_ms", &launches);
        launch_worst = launch_worst.max(tray.worst);
        let usage = report(fixture, "cpu_one_core_pct", &cpu);
        if !hidden {
            visible_cpu_worst = usage.worst;
        }
        report(fixture, "private_ws_bytes", &resident);
        report(fixture, "private_commit_bytes", &committed);
    }

    assert!(launch_worst <= 500.0, "tray exceeded 500 ms");
    assert!(
        visible_cpu_worst < 0.1,
        "visible idle exceeded one-core CPU budget"
    );
}

#[test]
#[ignore = "dedicated Windows 11 desktop, release build, 5,000 visible form transitions"]
fn sample_transitions() {
    let _session = release_session();
    let mut latencies = Vec::new();
    let mut growth = Vec::new();

    for run in 1..=RUNS {
        let sample = Sample::launch(false);
        sample.wait(SETTLE);
        let compact = sample.compact();
        for _ in 0..10 {
            sample.transition(true);
            sample.transition(false);
        }

        sample.wait(SETTLE);
        let before = sample.snapshot();
        before.report("stress", run, "warm");
        let mut times = Vec::with_capacity(1_000);
        for block in 1..=5 {
            for _ in 0..100 {
                times.push(sample.transition(true));
                times.push(sample.transition(false));
            }
            assert_eq!(sample.bounds(), Some(compact), "anchor drift");
            sample.wait(SETTLE);
            let after = sample.snapshot();
            after.report("stress", run, &format!("after_{}", block * 200));
            if block == 5 {
                growth.push(delta(before, after));
            }
        }

        let latency = report("stress", "geometry_ms", &times);
        latencies.push(latency.p95);
        sample.close();
    }

    report("stress", "run_p95_geometry_ms", &latencies);
    for (index, metric) in [
        "handles",
        "threads",
        "private_ws_bytes",
        "private_commit_bytes",
    ]
    .into_iter()
    .enumerate()
    {
        let values: Vec<_> = growth.iter().map(|run| run[index]).collect();
        report("stress", &format!("delta_{metric}"), &values);
    }
}

fn delta(before: Snapshot, after: Snapshot) -> [f64; 4] {
    [
        f64::from(after.handles) - f64::from(before.handles),
        f64::from(after.threads) - f64::from(before.threads),
        after.private_resident as f64 - before.private_resident as f64,
        after.private_commit as f64 - before.private_commit as f64,
    ]
}

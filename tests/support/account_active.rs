//! Explicit opt-in only. This measures a release account worker and its signed
//! CLI tree. It excludes the widget, indexing, compositor and authenticated data.
//! Signed-out accounts never poll, so only the first refresh is automatic.

use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Read};

use serde::{Deserialize, Serialize};

use super::*;
use crate::app::schedule::Suppression;
use crate::domain::account::AccountKind;
use crate::platform::process::resources::activity;

#[test]
#[ignore = "release only, two checks against the signed CLI with disposable profiles"]
fn signed_out_smoke() {
    run_series("signed_out_smoke", 2, Duration::from_secs(8));
}

// Preserve the number of refreshes in the longer series. This compressed
// workload measures burst cost, not utilization at the normal cadence.
#[test]
#[ignore = "release only, twelve signed-out checks in five minutes"]
fn signed_out_five_minutes() {
    run_series("signed_out_five_minutes", 12, Duration::from_secs(25));
}

#[test]
#[ignore = "release only, one hour of signed-out account work on a dedicated host"]
fn signed_out_hour() {
    run_series("signed_out_hour", 12, Duration::from_secs(300));
}

#[derive(Serialize, Deserialize)]
struct Run {
    offset_ms: u64,
    verify_ms: f64,
    probe_ms: f64,
    launch_ms: f64,
    initialize_ms: f64,
    read_ms: f64,
    shutdown_ms: f64,
    total_ms: f64,
    cli_cpu_ms: f64,
    tree: activity::Totals,
}

fn run_series(name: &str, count: u32, interval: Duration) {
    if cfg!(debug_assertions) {
        panic!("run the account workload with --release and --test-threads=1");
    }

    let test = format!("runtime::sync::tests::active::{name}");
    with_profile(|home| {
        if let Some(worker) = env::var_os(activity::WORKER) {
            assert_eq!(worker, test.as_str());
            // This process runs only this workload. Never forward a panic payload.
            std::panic::set_hook(Box::new(|failure| {
                if let Some(position) = failure.location() {
                    println!("\nWORKER_FAILED line={}", position.line());
                }
            }));
            exercise(home, count, interval);
        } else {
            measure(home, &test, count, interval);
        }
    });
}

fn with_profile(work: impl FnOnce(&Path)) {
    let root = env::temp_dir().join(format!("WinPrompt-run-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let cleanup = DropGuard::new(&root, |root| {
        let _ = fs::remove_dir_all(root);
    });

    fs::create_dir_all(root.join(r"profile\AppData\Local\Temp")).unwrap();
    fs::create_dir_all(root.join(r"profile\AppData\Roaming")).unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let guard = process::hold_directory(&home).unwrap();
    fs::write(
        home.join("config.toml"),
        concat!(
            "cli_auth_credentials_store = \"ephemeral\"\n",
            "check_for_update_on_startup = false\n",
            "[analytics]\nenabled = false\n",
        ),
    )
    .unwrap();

    work(&home);

    drop(guard);
    drop(cleanup);
    assert!(!root.try_exists().unwrap(), "profile cleanup failed");
}

fn measure(home: &Path, test: &str, count: u32, interval: Duration) {
    let duration = interval * count;
    let start = Instant::now();
    let Launch {
        process,
        input,
        output,
        mut errors,
    } = activity::launch_worker(home, test);
    drop(input);
    let worker = Witness::new(&process);

    // Keep diagnostics private, forwarding only the fixture's typed numeric output.
    let stderr = thread::spawn(move || io::copy(&mut errors, &mut io::sink()));
    let results = thread::spawn(move || receive_runs(output));

    let totals = activity::wait_for_exit(&process, duration + Duration::from_secs(60));
    let elapsed = start.elapsed();
    drop(process);
    stderr.join().unwrap().unwrap();
    let mut runs = results.join().unwrap();
    let totals = totals.expect("the account worker did not exit in time");
    let worker_ticks = worker.clean_exit();

    assert_eq!(runs.len(), count as usize);
    assert!(elapsed >= duration && elapsed < duration + Duration::from_secs(10));
    let tree = &runs.last().unwrap().tree;
    assert!(tree.processes > count, "version probe and CLI required");
    assert!(totals.processes > tree.processes);
    assert!(totals.peak_bytes >= tree.peak_bytes);
    let cli_ticks = tree.cpu_ticks;
    let cli_peak = tree.peak_bytes;
    let support_ticks = totals
        .cpu_ticks
        .checked_sub(worker_ticks + cli_ticks)
        .unwrap();

    runs.sort_by(|a, b| a.total_ms.total_cmp(&b.total_ms));
    let median = runs[runs.len() / 2 - 1]
        .total_ms
        .midpoint(runs[runs.len() / 2].total_ms);

    println!(
        "fixture=account-signed-out package={} arch={} wall_s={:.3} count={} interval_s={} \
         median_total_ms={median:.3} max_total_ms={:.3} worker_cpu_ms={:.3} cli_tree_cpu_ms={:.3} \
         support_cpu_ms={:.3} combined_cpu_ms={:.3} combined_one_core_pct={:.5} \
         cli_peak_bytes={cli_peak} peak_job_bytes={} processes={} active=0",
        env!("CARGO_PKG_VERSION"),
        env::consts::ARCH,
        elapsed.as_secs_f64(),
        count,
        interval.as_secs(),
        runs.last().unwrap().total_ms,
        worker_ticks as f64 / 10_000.0,
        cli_ticks as f64 / 10_000.0,
        support_ticks as f64 / 10_000.0,
        totals.cpu_ticks as f64 / 10_000.0,
        totals.cpu_ticks as f64 / 100_000.0 / elapsed.as_secs_f64(),
        totals.peak_bytes,
        totals.processes,
    );
}

fn receive_runs(output: impl Read) -> Vec<Run> {
    let mut results = Vec::<Run>::new();
    for line in BufReader::new(output.take(64 * 1024)).lines() {
        let line = line.unwrap();
        if let Some(number) = line.strip_prefix("WORKER_FAILED line=") {
            println!("worker failed at line {}", number.parse::<u32>().unwrap());
        }
        if let Some(row) = line.strip_prefix("WINPROMPT_RUN ") {
            let run: Run = serde_json::from_str(row).unwrap();
            let prior = results.last().map_or(0, |run| run.tree.cpu_ticks);
            let cli_ticks = run.tree.cpu_ticks.checked_sub(prior).unwrap();
            println!(
                "run={} offset_ms={} verify_ms={:.3} probe_ms={:.3} launch_ms={:.3} \
                     initialize_ms={:.3} read_ms={:.3} shutdown_ms={:.3} total_ms={:.3} \
                     app_server_cpu_ms={:.3} cli_tree_cpu_ms={:.3} cli_processes={} active_cli=0",
                results.len() + 1,
                run.offset_ms,
                run.verify_ms,
                run.probe_ms,
                run.launch_ms,
                run.initialize_ms,
                run.read_ms,
                run.shutdown_ms,
                run.total_ms,
                run.cli_cpu_ms,
                cli_ticks as f64 / 10_000.0,
                run.tree.processes,
            );
            results.push(run);
        }
    }
    results
}

fn exercise(home: &Path, count: u32, interval: Duration) {
    let tree = activity::CliTree::new();
    let mut account = Account::default();
    account.connect(now(0));
    account.visible(true, now(0));
    let start = Instant::now();
    let clock = || {
        let elapsed = start.elapsed();
        Now {
            elapsed,
            unix: elapsed.as_secs() as i64,
        }
    };

    for index in 0..count {
        let offset = index * interval;
        thread::sleep(offset.saturating_sub(start.elapsed()));
        let at = clock();
        assert!(
            at.elapsed < offset + Duration::from_secs(2),
            "interrupted workload"
        );
        if index != 0 {
            assert_eq!(account.next(at), None);
            account.manual(Action::Refresh, at);
        }

        let request = account.due(at).unwrap();
        assert_eq!(request.action, Action::Refresh);
        account.started(request, at);
        let (observation, run) = burst(&tree, home, at.elapsed, index == 0);
        assert!(account.finish(request, observation, clock()));
        assert_eq!(account.suppression(), Some(Suppression::SignInRequired));
        assert_eq!(account.next(clock()), None);
        println!("\nWINPROMPT_RUN {}", serde_json::to_string(&run).unwrap());
    }

    thread::sleep((count * interval).saturating_sub(start.elapsed()));
    tree.totals();
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn burst(
    tree: &activity::CliTree,
    home: &Path,
    offset: Duration,
    first: bool,
) -> (AccountRead, Run) {
    let start = Instant::now();
    let limit = budget(REFRESH);
    let exe = process::installed_cli().expect("signed Codex CLI required");
    let cli = Cli::open(&exe).expect("verify installed publisher before launch");
    let verified = Instant::now();
    let stamp = cli.stamp();
    if first {
        let launch = tree.launch(&cli, home, Invocation::Version);
        probe(&limit, launch).unwrap();
        PROBED.set(Some(stamp));
    } else {
        assert!(PROBED.get() == Some(stamp), "CLI changed during series");
    }

    limit.remaining().unwrap();
    let probed = Instant::now();
    let launch = tree.launch(&cli, home, Invocation::AppServer);
    let launched = Instant::now();
    drop(cli);
    let witness = Witness::new(&launch.process);
    let mut connection = Connection::attach(&limit, launch).unwrap();
    let mut transport = ReadOnly {
        pipes: &mut connection.pipes,
        initialized: None,
    };
    let read = codex::read(&mut transport, home, Action::Refresh, |_| {
        panic!("interactive handoff in signed-out fixture")
    });
    let observed = Instant::now();
    let initialized = transport.initialized.unwrap();
    limit.remaining().unwrap();
    let snapshot = read.result.as_ref().unwrap();
    assert_eq!(snapshot.kind, AccountKind::SignedOut);
    assert!(snapshot.limits.is_err() && snapshot.activity.is_none());

    assert!(connection.finish(), "CLI did not exit cleanly");
    let ticks = witness.clean_exit();
    let tree = tree.totals();
    let exited = Instant::now();
    let run = Run {
        offset_ms: u64::try_from(offset.as_millis()).unwrap(),
        verify_ms: ms(verified - start),
        probe_ms: if first { ms(probed - verified) } else { 0.0 },
        launch_ms: ms(launched - probed),
        initialize_ms: ms(initialized - launched),
        read_ms: ms(observed - initialized),
        shutdown_ms: ms(exited - observed),
        total_ms: ms(exited - start),
        cli_cpu_ms: ticks as f64 / 10_000.0,
        tree,
    };
    (read, run)
}

/// Refuse any additional account request even if the CLI behaves unexpectedly.
struct ReadOnly<'a, 'b> {
    pipes: &'a mut Pipes<'b>,
    initialized: Option<Instant>,
}

impl Transport for ReadOnly<'_, '_> {
    fn send(&mut self, message: serde_json::Value) -> Result<(), Failure> {
        match message["method"].as_str() {
            Some("initialized") if self.initialized.is_none() => {
                self.pipes.send(message)?;
                self.initialized = Some(Instant::now());
                return Ok(());
            }
            Some("initialize" | "account/gatewayOAuth/read") => {}
            Some("account/read") if message["params"] == json!({"refreshToken":false}) => {}
            _ => return Err(Failure::Protocol),
        }
        self.pipes.send(message)
    }

    fn receive(&mut self) -> Result<Vec<u8>, Failure> {
        self.pipes.receive()
    }

    fn cancel(&mut self, _: serde_json::Value) {
        panic!("login cancellation in a signed-out read");
    }
}

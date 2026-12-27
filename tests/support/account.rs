//! Real Windows pipes and process containment, with no dependency on an installed CLI.

use std::mem::DropGuard;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::thread;

use serde_json::json;

use super::*;

fn budget(duration: Duration) -> Budget {
    Budget {
        deadline: Instant::now() + duration,
        cancelled: Arc::default(),
    }
}

fn connect<'a>(exe: &Path, home: &Path, scenario: &str, budget: &'a Budget) -> Connection<'a> {
    let launch = process::fixture(exe, home, scenario).unwrap();
    Connection::attach(budget, launch).unwrap()
}

#[test]
fn exercises_private_pipes_deadlines_and_job_ownership() {
    let root = std::env::temp_dir().join(format!("WinPrompt-account-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let _cleanup = DropGuard::new(&root, |root| {
        let _ = std::fs::remove_dir_all(root);
    });
    let home = root.join("disposable home");
    std::fs::create_dir(&home).unwrap();
    let helper = root.join("fake-codex.exe");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake_codex.rs");
    let compiled = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .args(["--edition=2024", "-C", "debuginfo=0", "-o"])
        .arg(&helper)
        .arg(source)
        .creation_flags(0x0800_0000)
        .status()
        .unwrap();
    assert!(compiled.success());

    // This copy of the exact same program does not belong to any of our jobs.
    let independent = Command::new(&helper)
        .arg("stall")
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut witness = DropGuard::new(independent, |mut child| {
        let _ = child.kill();
        let _ = child.wait();
    });

    complete_request(&helper, &home);
    interrupted_login(&helper, &home);
    interrupted_browser_handoff(&helper, &home);
    interrupted_pipes(&helper, &home);
    blocked_writer(&helper, &home);
    cancelled_reader(&helper, &home);
    inherited_output(&helper, &home);

    assert!(witness.try_wait().unwrap().is_none());
}

fn complete_request(exe: &Path, home: &Path) {
    let limit = budget(REFRESH);
    let mut connection = connect(exe, home, "read", &limit);

    let result = codex::read(&mut connection.pipes, home, Action::Refresh, |_| {
        panic!("refresh attempted an interactive handoff")
    })
    .unwrap();

    let limits = result.limits.unwrap();
    assert_eq!(limits.buckets[0].windows[0].remaining, Some(38));
}

fn interrupted_login(exe: &Path, home: &Path) {
    let limit = budget(REFRESH);
    let mut connection = connect(exe, home, "login", &limit);

    let result = codex::read(&mut connection.pipes, home, Action::SignIn, |_| {
        limit.cancelled.store(true, Ordering::Release);
        Err(Failure::Cancelled)
    });
    drop(connection);

    assert_eq!(result, Err(Failure::Cancelled));
    assert_eq!(std::fs::read(home.join("cancelled")).unwrap(), b"ack");
}

fn interrupted_browser_handoff(exe: &Path, home: &Path) {
    for expected in [Failure::Cancelled, Failure::TimedOut] {
        let marker = home.join("cancelled");
        std::fs::remove_file(&marker).unwrap();
        let limit = budget(REFRESH);
        let mut connection = connect(exe, home, "login", &limit);
        let (browser, response) = std::sync::mpsc::sync_channel::<bool>(1);

        let result = codex::read(&mut connection.pipes, home, Action::SignIn, |_| {
            let signal = Arc::clone(&limit.cancelled);
            let stop = thread::spawn(move || {
                if expected == Failure::Cancelled {
                    thread::sleep(Duration::from_millis(40));
                    signal.store(true, Ordering::Release);
                }
            });
            let handoff = Budget {
                deadline: if expected == Failure::TimedOut {
                    Instant::now() + Duration::from_millis(100)
                } else {
                    limit.deadline
                },
                cancelled: Arc::clone(&limit.cancelled),
            };

            let result = wait_for_browser(&handoff, response);
            stop.join().unwrap();
            result
        });
        drop(connection);

        assert_eq!(result, Err(expected));
        assert_eq!(std::fs::read(marker).unwrap(), b"ack");
        assert!(browser.send(true).is_err());
    }
}

fn interrupted_pipes(exe: &Path, home: &Path) {
    let limit = budget(REFRESH);
    let mut exited = connect(exe, home, "exit", &limit);

    assert_eq!(exited.pipes.receive(), Err(Failure::Transport));
    assert_eq!(exited.pipes.send(json!({})), Err(Failure::Transport));
    drop(exited);

    let mut oversized = connect(exe, home, "oversized", &limit);
    assert_eq!(oversized.pipes.receive(), Err(Failure::Protocol));
    drop(oversized);

    let mut flood = connect(exe, home, "flood", &limit);
    assert_eq!(flood.pipes.receive().unwrap(), b"{}");
    drop(flood);
}

fn blocked_writer(exe: &Path, home: &Path) {
    let limit = budget(Duration::from_secs(1));
    let mut connection = connect(exe, home, "stall", &limit);
    assert_eq!(connection.pipes.receive().unwrap(), b"ready");

    let write = connection
        .pipes
        .send(json!({"data": "x".repeat(512 * 1024)}));
    drop(connection);

    assert_eq!(write, Err(Failure::TimedOut));
    assert!(Instant::now() < limit.deadline + GRACE);
}

fn cancelled_reader(exe: &Path, home: &Path) {
    let limit = budget(REFRESH);
    let mut connection = connect(exe, home, "stall", &limit);
    assert_eq!(connection.pipes.receive().unwrap(), b"ready");
    let signal = Arc::clone(&limit.cancelled);
    let start = Instant::now();

    let cancel = thread::spawn(move || {
        thread::sleep(Duration::from_millis(40));
        signal.store(true, Ordering::Release);
    });
    let read = connection.pipes.receive();
    drop(connection);
    cancel.join().unwrap();

    assert_eq!(read, Err(Failure::Cancelled));
    assert!(start.elapsed() < GRACE);
}

fn inherited_output(exe: &Path, home: &Path) {
    let limit = budget(REFRESH);
    let mut connection = connect(exe, home, "descendant", &limit);
    assert_eq!(connection.pipes.receive().unwrap(), b"ready");

    let start = Instant::now();
    drop(connection);

    // A surviving grandchild would hold stdout open for fifteen seconds.
    assert!(start.elapsed() < GRACE + Duration::from_secs(1));
}

#[test]
#[ignore = "requires the signed Codex CLI 0.180.0 installation and a disposable home"]
fn installed_cli_signed_out() {
    use crate::domain::account::AccountKind;

    let home = std::env::temp_dir().join(format!("WinPrompt-no-auth-{}", std::process::id()));
    std::fs::create_dir(&home).unwrap();
    let _cleanup = DropGuard::new(&home, |path| {
        let _ = std::fs::remove_dir_all(path);
    });
    std::fs::write(
        home.join("config.toml"),
        "cli_auth_credentials_store = \"ephemeral\"\ncheck_for_update_on_startup = false\n[analytics]\nenabled = false\n",
    ).unwrap();
    let exe = process::installed_cli().expect("supported Codex installation required");

    let start = Instant::now();
    let result = run(&exe, &home, Action::Refresh, Arc::default()).unwrap();

    assert_eq!(result.kind, AccountKind::SignedOut);
    assert!(result.limits.is_err());
    assert!(result.activity.is_none());
    println!(
        "Verified signed-out burst and cleanup in {:?}",
        start.elapsed()
    );
}

//! Opt-in end-to-end tray and data delivery test on a Windows desktop.
//! The observer never opens the widget or injects mouse or keyboard input.

use std::cell::Cell;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::mem::DropGuard;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use jiff::Timestamp;

use super::{sync, ui::Ui};
use crate::app::{AppState, Binding, Command, Event, Preferences};
use crate::domain::period::Period;
use crate::platform::dispatcher::Dispatcher;
use crate::platform::local::{Instance, scope_id};
use crate::platform::process::resources::response::{self as native, Tray};
use crate::storage::settings;

const TEST: &str = "runtime::response::loaded_tray";
const ROWS: u64 = 4096;
const TOKENS: u64 = 14_600;
const RUNS: usize = 5;
const PULSES: usize = 100;

static ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Start,
    Waiting,
    Indexing,
    Imported,
    Published,
}

thread_local! {
    static PHASE: Cell<Phase> = const { Cell::new(Phase::Start) };
}

pub(super) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Runs on the real UI thread after worker messages have passed through the reducer.
pub(super) fn observe(state: &mut AppState, registered: bool) {
    if !active() || state.exiting || state.persistence.loading() {
        return;
    }
    assert!(registered && state.prefs.tray_only && !state.widget_visible());
    assert!(state.connection.bound.is_some());
    assert!(state.connection.account.failure().is_none());
    assert!(state.history.problem.is_none());

    if PHASE.get() == Phase::Start {
        state.update(Event::Command(Command::Refresh), &[]);
        assert!(state.connection.account.due(state.clock.now).is_some());
        PHASE.set(Phase::Waiting);
        println!("\nWP_UI READY");
    }
    let Some(observation) = &state.history.latest else {
        return;
    };
    assert!(observation.watching);
    let summary = &observation.summaries[Period::SevenDays.index()];
    if summary.indexing {
        if PHASE.get() == Phase::Waiting {
            PHASE.set(Phase::Indexing);
            println!("\nWP_UI INDEXING");
        }
        return;
    }

    assert!(summary.gaps.is_empty());
    let total = summary.totals.unwrap().tokens;
    if total == ROWS * TOKENS && PHASE.get() == Phase::Indexing {
        PHASE.set(Phase::Imported);
        println!("\nWP_UI IMPORTED");
    } else if total == (ROWS + 1) * TOKENS && PHASE.get() == Phase::Imported {
        PHASE.set(Phase::Published);
        println!("\nWP_UI PUBLISHED");
    }
}

#[test]
#[ignore = "release only, requires Explorer and an unlocked Windows 11 desktop"]
fn loaded_tray() {
    if cfg!(debug_assertions) {
        panic!("run the isolated tray workload with --release and --test-threads=1");
    }

    if let Some(run) = env::var_os(native::WORKER) {
        subject(run.to_str().unwrap().parse().unwrap());
        return;
    }

    sync::with_peer("response", |_, home| {
        let history = History::new(home);
        println!(
            "fixture=tray rows={ROWS} bytes={} append={}",
            history.len,
            history.append.len()
        );
        let mut results = Vec::with_capacity(RUNS);
        for run in 0..=RUNS {
            let trial = measure(home, &history, run);
            trial.report(run);
            if run > 0 {
                results.push(trial);
            }
            history.reset();
        }

        report(&results);
    });
}

fn data(home: &Path, run: usize) -> PathBuf {
    assert!(run <= RUNS && home.ends_with("disposable home"));
    let root = home.parent().unwrap();
    assert!(
        root.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("WinPrompt-response-")
    );
    root.join(format!("private-{run}"))
}

fn subject(run: usize) {
    let home = PathBuf::from(env::var_os("CODEX_HOME").unwrap());
    let path = data(&home, run);
    assert!(path.is_dir());
    ACTIVE.store(true, Ordering::Release);
    let _dispatcher = Dispatcher::new().unwrap();
    let instance = Instance::at(&path).unwrap().unwrap();
    let mut ui = Ui::new(None, true).unwrap();

    ui.run(Some(instance.directory())).unwrap();

    assert!(PHASE.get() == Phase::Published);
}

fn prepare(home: &Path, run: usize) {
    let scope = scope_id(home).unwrap();
    let settings = Preferences {
        tray_only: true,
        account: Some(Binding {
            home: scope,
            cli: [17; 32],
        }),
        history: Some(scope),
        ..Default::default()
    };
    let folder = Instance::at(&data(home, run)).unwrap().unwrap();
    folder
        .directory()
        .write_settings(&settings::encode(&settings).unwrap())
        .unwrap();
}

struct History {
    sessions: PathBuf,
    path: PathBuf,
    append: String,
    len: u64,
}

impl History {
    fn new(home: &Path) -> Self {
        let sessions = home.join("sessions");
        let path = sessions.join(
            "2026/12/27/rollout-2026-12-27T01-00-00-11111111-0000-7000-a000-123456789abc.jsonl",
        );
        fs::create_dir(&sessions).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let template = include_str!("../fixtures/rollout-0.180.0.jsonl")
            .lines()
            .next()
            .unwrap()
            .replace("2026-12-27T01:00:00.001Z", &Timestamp::now().to_string());
        let item = |n| {
            template.replace("resp_PRIVATE_SENTINEL", &format!("PRIVATE_SENTINEL_{n:08}")) + "\n"
        };
        let filler = format!(
            "{{\"type\":\"response_item\",\"payload\":{{\"text\":\"{}\"}}}}\n",
            "x".repeat(32_768)
        );

        let mut writer = BufWriter::new(File::create(&path).unwrap());
        for i in 0..ROWS {
            writer.write_all(filler.as_bytes()).unwrap();
            writer.write_all(item(i).as_bytes()).unwrap();
        }
        writer.flush().unwrap();
        let len = writer.get_ref().metadata().unwrap().len();

        Self {
            sessions,
            path,
            append: item(ROWS),
            len,
        }
    }

    fn extend(&self) {
        let mut file = OpenOptions::new().append(true).open(&self.path).unwrap();
        file.write_all(self.append.as_bytes()).unwrap();
    }

    fn reset(&self) {
        OpenOptions::new()
            .write(true)
            .open(&self.path)
            .unwrap()
            .set_len(self.len)
            .unwrap();
    }
}

impl Drop for History {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.sessions).unwrap();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Notice {
    Ready,
    Indexing,
    Imported,
    Published,
    Reaped,
}

fn forward(output: impl Read, sender: Sender<(Notice, Instant)>) {
    for line in BufReader::new(output.take(64 * 1024)).lines() {
        let notice = match line.unwrap().as_str() {
            "WP_UI READY" => Notice::Ready,
            "WP_UI INDEXING" => Notice::Indexing,
            "WP_UI IMPORTED" => Notice::Imported,
            "WP_UI PUBLISHED" => Notice::Published,
            "WP_UI REAPED" => Notice::Reaped,
            _ => continue,
        };
        if sender.send((notice, Instant::now())).is_err() {
            return;
        }
    }
}

struct Trial {
    tray: Duration,
    ready: Duration,
    pulses: [Duration; PULSES],
    import: Duration,
    append: Duration,
    stop: Duration,
}

fn measure(home: &Path, history: &History, run: usize) -> Trial {
    prepare(home, run);
    let marker = home.parent().unwrap().join("read.pending");
    assert!(!marker.try_exists().unwrap());
    let (sender, receiver) = mpsc::channel();

    let start = Instant::now();
    let (launch, pid) = native::launch(home, TEST, run);
    drop(launch.input);
    let mut errors = launch.errors;
    let stderr = thread::spawn(move || io::copy(&mut errors, &mut io::sink()));
    let output = thread::spawn(move || forward(launch.output, sender));
    let icon = Tray::wait(pid, start);
    let tray = start.elapsed();
    let owner = DropGuard::new((icon, launch.process), |(icon, process)| {
        icon.close();
        process.finish(Duration::from_secs(5));
    });
    let icon = &owner.0;
    let wait = |expected| {
        let (actual, time) = receiver.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(actual, expected);
        time
    };

    // Require Explorer registration, an accepted refresh intent and an actual
    // round trip through the host before treating the tray as usable.
    wait(Notice::Ready);
    icon.pulse();
    let ready = start.elapsed();
    icon.check_hidden();

    wait(Notice::Indexing);
    while !marker.try_exists().unwrap() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "missing held request"
        );
        thread::sleep(Duration::from_millis(1));
    }

    let mut pulses = [Duration::ZERO; PULSES];
    for group in pulses.chunks_mut(10) {
        thread::sleep(Duration::from_millis(1));
        for latency in group {
            *latency = icon.pulse();
        }
    }
    let last = Instant::now();
    let imported = wait(Notice::Imported);
    assert!(imported > last, "import finished before all probes");
    let import = imported - start;

    let write = Instant::now();
    history.extend();
    let append = wait(Notice::Published) - write;
    assert!(
        marker.try_exists().unwrap(),
        "CLI stopped before publication"
    );
    icon.check_hidden();

    let (icon, process) = DropGuard::dismiss(owner);
    let closing = Instant::now();
    assert!(icon.close());
    assert!(process.finish(Duration::from_secs(5)));
    let stop = closing.elapsed();
    wait(Notice::Reaped);
    output.join().unwrap();
    stderr.join().unwrap().unwrap();
    assert!(icon.removed());
    assert!(!marker.try_exists().unwrap(), "peer did not observe EOF");

    pulses.sort_unstable();
    Trial {
        tray,
        ready,
        pulses,
        import,
        append,
        stop,
    }
}

fn ms(value: Duration) -> f64 {
    value.as_secs_f64() * 1_000.0
}

impl Trial {
    fn report(&self, run: usize) {
        println!(
            "run={run} tray_ms={:.3} usable_ms={:.3} probes={PULSES} wm_null_p95_ms={:.3} \
             wm_null_max_ms={:.3} imported_ms={:.3} append_ms={:.3} shutdown_ms={:.3}",
            ms(self.tray),
            ms(self.ready),
            ms(self.pulses[94]),
            ms(self.pulses[99]),
            ms(self.import),
            ms(self.append),
            ms(self.stop)
        );
    }
}

fn report(trials: &[Trial]) {
    for (name, sample) in [
        ("usable", trials.iter().map(|t| t.ready).collect::<Vec<_>>()),
        ("wm_null_p95", trials.iter().map(|t| t.pulses[94]).collect()),
        ("append", trials.iter().map(|t| t.append).collect()),
    ] {
        let mut sample = sample;
        sample.sort_unstable();
        println!(
            "fixture=tray metric={name} runs={RUNS} median_ms={:.3} worst_ms={:.3}",
            ms(sample[RUNS / 2]),
            ms(sample[RUNS - 1])
        );
    }
    assert!(
        trials
            .iter()
            .all(|trial| trial.ready <= Duration::from_millis(500)),
        "tray readiness exceeded 500 ms"
    );
    assert!(
        trials
            .iter()
            .all(|trial| trial.append <= Duration::from_secs(2)),
        "publication exceeded two seconds"
    );
}

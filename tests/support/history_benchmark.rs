//! Standalone local worker probe. Run alone in a release test process on a fixed desktop.
//! Timings end at the committed snapshot. They exclude UI, debounce and rendering.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessHandleCount, GetProcessIoCounters, IO_COUNTERS,
    WaitForSingleObject,
};

use crate::history_fixture::Fixture;
use crate::platform::watch::{Changes, Watch};
use crate::runtime::local::History;

fn io_counters() -> IO_COUNTERS {
    let mut counters = IO_COUNTERS::default();
    // SAFETY: the live process pseudo-handle is used only while writing the local counters.
    unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters).unwrap() }
    counters
}

fn read_bytes() -> u64 {
    io_counters().ReadTransferCount
}

pub(crate) fn handles() -> u32 {
    let mut count = 0;
    // SAFETY: the current process always exists while the stack output remains valid.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count).unwrap() }
    count
}

fn settle(history: &mut History, when: Timestamp, expected: usize) -> u128 {
    let mut worst = 0;
    while history.delay(when) == Some(Duration::ZERO) {
        let start = Instant::now();
        history.step(when, || false).unwrap();
        worst = worst.max(start.elapsed().as_micros());
    }
    assert_eq!(history.delay(when), None);
    let snapshot = history.snapshot();
    let totals = snapshot[0].totals.unwrap();
    assert_eq!(totals.tokens, 14_600 * expected as u64);
    assert_eq!(
        totals.trillionths.unwrap(),
        46_300_000_000 * expected as u128
    );
    assert!(snapshot[0].gaps.is_empty());

    worst
}

#[test]
#[ignore = "Run in isolation with --release --ignored --nocapture to measure process I/O"]
fn incremental_history_after_import() {
    let temp = Fixture::new();
    let home = temp.0.join("home");
    let file = home
        .join("sessions/2026/12/27")
        .join("rollout-2026-12-27T01-00-00-11111111-0000-7000-a000-123456789abc.jsonl");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let template = include_str!("../fixtures/rollout-0.180.0.jsonl")
        .lines()
        .next()
        .unwrap();
    let item =
        |n| template.replace("resp_PRIVATE_SENTINEL", &format!("PRIVATE_SENTINEL_{n:08}")) + "\n";
    let filler = format!(
        "{{\"type\":\"response_item\",\"payload\":{{\"text\":\"{}\"}}}}\n",
        "x".repeat(32_768)
    );
    let now = "2026-12-27T02:00:00Z".parse().unwrap();
    let baseline = 4096;

    {
        let mut writer = BufWriter::new(File::create(&file).unwrap());
        for i in 0..baseline {
            writer.write_all(filler.as_bytes()).unwrap();
            writer.write_all(item(i).as_bytes()).unwrap();
        }
        writer.flush().unwrap();
    }

    let initial_length = file.metadata().unwrap().len();
    println!("bytes {initial_length} append {}", item(baseline).len());

    // Run 0 warms the caches. Every trial starts at the same fixed end with a new database.
    for iteration in 0..6 {
        let mut count = baseline;
        let database = temp.0.join(format!("index-{iteration}.sqlite3"));
        let start = Instant::now();
        let initial_io = read_bytes();
        let mut history = History::open(&home, &database, [0; 32], now, TimeZone::UTC).unwrap();
        let longest = settle(&mut history, now, count);
        let indexing = start.elapsed().as_micros();
        let import_io = read_bytes() - initial_io;
        drop(history);

        let start = Instant::now();
        let initial_io = read_bytes();
        let mut history = History::open(&home, &database, [0; 32], now, TimeZone::UTC).unwrap();
        settle(&mut history, now, count);
        let restart = start.elapsed().as_micros();
        let restart_io = read_bytes() - initial_io;
        let mut watch = Watch::start(&home).unwrap();
        let mut latency = Vec::with_capacity(100);
        let mut transfer = Vec::with_capacity(100);
        for _ in 0..100 {
            let next = item(count);
            let start = Instant::now();
            let initial_io = read_bytes();
            let mut writer = OpenOptions::new().append(true).open(&file).unwrap();
            writer.write_all(next.as_bytes()).unwrap();
            drop(writer);
            count += 1;

            loop {
                assert!(start.elapsed().as_secs() < 3);
                // SAFETY: the borrowed kernel event remains live throughout this bounded wait.
                let event =
                    unsafe { WaitForSingleObject(HANDLE(watch.handle().as_raw_handle()), 3000) };
                assert_eq!(event, WAIT_OBJECT_0);
                if let Changes::Paths(paths) = watch.drain().unwrap()
                    && paths.contains(&file)
                {
                    history.changed(&file);
                    break;
                }
            }
            settle(&mut history, now, count);
            latency.push(start.elapsed().as_micros());
            transfer.push(read_bytes() - initial_io);
        }

        latency.sort();
        transfer.sort();
        println!(
            "run={iteration} index_us={indexing} indexed_read={import_io} worst_step_us={longest} \
             reopen_us={restart} reopen_read={restart_io} append_med_us={} append_p95_us={} \
             append_worst_us={} read_med={} read_max={}",
            latency[49], latency[94], latency[99], transfer[49], transfer[99]
        );

        assert!(latency[99] < 2_000_000);
        assert!(transfer[99] < initial_length);
        drop(watch);
        drop(history);
        OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(initial_length)
            .unwrap();
    }

    let before = handles();
    for _ in 0..1000 {
        drop(Watch::start(&home).unwrap());
    }
    println!("watch1000 before={before} after={}", handles());
}

fn dense_item(n: u64) -> String {
    let template = include_str!("../fixtures/rollout-0.180.0.jsonl")
        .lines()
        .next()
        .unwrap();
    let stamp = format!("01:00:{:02}.{:03}", n / 1000, n % 1000);

    template
        .replace("resp_PRIVATE_SENTINEL", &format!("PRIVATE_SENTINEL_{n:08}"))
        .replace("01:00:00.001", &stamp)
        + "\n"
}

fn write_live(history: &mut History, path: &Path, item: &str) {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(item.as_bytes())
        .unwrap();
    history.changed(path);
}

/// Follow the worker's real deadline. Keep the hold and the first inventory
/// separate from the cost of the confirmed reconciliation and deletion.
fn wait_for_recheck(history: &mut History, jump: Timestamp) -> (Timestamp, Duration) {
    let start = Instant::now();
    history.set_calendar(jump, TimeZone::UTC).unwrap();
    while history.busy() {
        history.step(jump, || false).unwrap();
    }

    assert!(
        history
            .snapshot()
            .iter()
            .all(|s| s.indexing && s.totals.is_none())
    );
    let delay = history.delay(jump).expect("pending retention check");
    assert!(delay <= Duration::from_secs(5));
    thread::sleep(delay);
    assert_eq!(history.delay(jump), Some(Duration::ZERO));

    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_secs(5));
    let when =
        Timestamp::from_millisecond(jump.as_millisecond() + elapsed.as_millis() as i64).unwrap();
    (when, elapsed)
}

/// Timestamps and response hashes have independent orderings. After the first
/// batch, append to that source and time 100 notifications for another file.
#[test]
#[ignore = "Run alone in release mode to measure short-record indexing and expiry"]
fn dense_history_with_live_appends_and_pruning() {
    let temp = Fixture::new();
    let home = temp.0.join("home");
    let directory = home.join("sessions/2026/12/27");
    let file =
        directory.join("rollout-2026-12-27T01-00-00-11111111-0000-7000-a000-123456789abc.jsonl");
    let live =
        directory.join("rollout-2026-12-27T01-00-01-11111111-0000-7000-a000-123456789abc.jsonl");
    fs::create_dir_all(&directory).unwrap();

    let now = "2026-12-27T02:00:00Z".parse().unwrap();
    let later = "2027-02-01T02:00:00Z".parse().unwrap();
    let count = 50_000;
    {
        let mut writer = BufWriter::new(File::create(&file).unwrap());
        for i in 0..count {
            writer.write_all(dense_item(i).as_bytes()).unwrap();
        }
        writer.flush().unwrap();
    }
    let initial_length = file.metadata().unwrap().len();
    println!("bytes={initial_length} append={}", dense_item(count).len());

    for iteration in 0..6 {
        let database = temp.0.join(format!("index-{iteration}.sqlite3"));
        let start = Instant::now();
        let initial = io_counters();
        let mut history = History::open(&home, &database, [0; 32], now, TimeZone::UTC).unwrap();
        let mut longest = 0;
        let mut sent: Option<Instant> = None;
        let mut live_latency = Vec::with_capacity(100);
        while history.busy() {
            let step = Instant::now();
            history.step(now, || false).unwrap();
            longest = longest.max(step.elapsed().as_micros());
            let Some(totals) = history.snapshot()[0].totals else {
                continue;
            };

            if let Some(at) = sent
                && totals.tokens % 14_600 == live_latency.len() as u64 + 1
            {
                live_latency.push(at.elapsed().as_micros());
                assert!(
                    totals.tokens < count * 14_600,
                    "live data waited for backfill"
                );
                sent = None;
            }

            if sent.is_none() && live_latency.len() < 100 {
                if live_latency.is_empty() {
                    write_live(&mut history, &file, &dense_item(count));
                }

                // Each live response has one extra ordinary input token as a marker.
                let other = dense_item(count + 1 + live_latency.len() as u64)
                    .replace(":12000,", ":12001,")
                    .replace(":14600}", ":14601}");
                write_live(&mut history, &live, &other);
                sent = Some(Instant::now());
            }
        }

        let indexing = start.elapsed().as_micros();
        let finished = io_counters();
        let import_io = finished.ReadTransferCount - initial.ReadTransferCount;
        let import_write = finished.WriteTransferCount - initial.WriteTransferCount;
        assert_eq!(live_latency.len(), 100);
        live_latency.sort_unstable();
        let snapshot = history.snapshot();
        let totals = snapshot[0].totals.unwrap();
        assert_eq!(totals.tokens, 14_600 * (count + 101) + 100);
        let price = 46_300_000_000 * u128::from(count + 101) + 100 * 2_000_000;
        assert_eq!(totals.trillionths, Some(price));
        assert!(snapshot[0].gaps.is_empty());
        drop(history);

        let start = Instant::now();
        let initial_io = read_bytes();
        let mut history = History::open(&home, &database, [0; 32], now, TimeZone::UTC).unwrap();
        while history.busy() {
            history.step(now, || false).unwrap();
        }
        let restart = start.elapsed().as_micros();
        let restart_io = read_bytes() - initial_io;
        assert_eq!(history.snapshot(), snapshot);

        let (checked, hold) = wait_for_recheck(&mut history, later);
        let start = Instant::now();
        let initial = io_counters();
        let prune_worst = settle(&mut history, checked, 0);
        let prune = start.elapsed().as_micros();
        let finished = io_counters();
        let prune_io = finished.ReadTransferCount - initial.ReadTransferCount;
        let prune_write = finished.WriteTransferCount - initial.WriteTransferCount;
        drop(history);

        let db = rusqlite::Connection::open(&database).unwrap();
        let facts: usize = db
            .query_row("SELECT count(*) FROM fact", [], |r| r.get(0))
            .unwrap();
        assert_eq!(facts, 0);
        println!(
            "run={iteration} index_us={indexing} indexed_read={import_io} indexed_write={import_write} \
             worst_step_us={longest} live_p95_us={} live_worst_us={} reopen_us={restart} \
             reopen_read={restart_io} hold_us={} prune_us={prune} prune_read={prune_io} \
             prune_write={prune_write} prune_worst_us={prune_worst}",
            live_latency[94],
            live_latency[99],
            hold.as_micros()
        );

        fs::remove_file(&live).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(initial_length)
            .unwrap();
    }
}

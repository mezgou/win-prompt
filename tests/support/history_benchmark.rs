//! Standalone local worker probe. Run alone in a release test process on a fixed desktop.
//! Timings end at the committed snapshot. They exclude UI, debounce and rendering.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::windows::io::AsRawHandle;
use std::time::Instant;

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

fn read_bytes() -> u64 {
    let mut counters = IO_COUNTERS::default();
    // SAFETY: the live process pseudo-handle is used only while writing the local counters.
    unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters).unwrap() }
    counters.ReadTransferCount
}

fn handles() -> u32 {
    let mut count = 0;
    // SAFETY: the current process always exists while the stack output remains valid.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count).unwrap() }
    count
}

fn settle(history: &mut History, when: Timestamp, expected: usize) -> u128 {
    let mut worst = 0;
    while history.busy() {
        let start = Instant::now();
        history.step(when, || false).unwrap();
        worst = worst.max(start.elapsed().as_micros());
    }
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

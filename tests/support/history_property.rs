//! Differential replay using generated response groups and independently specified UTC windows.

use std::fs;
use std::path::Path;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rusqlite::{Connection, OpenFlags};
use serde_json::json;

use crate::domain::usage::{Gap, Totals};
use crate::history_fixture::Fixture;
use crate::runtime::local::History;

const PRIVATE: &str = "WP_PRIVATE_SYNTH_84D";
const MODELS: [&str; 5] = [
    "gpt-6-sol",
    "gpt-6-luna",
    "gpt-5.4",
    PRIVATE,
    "WP_PRIVATE_SYNTH_84D-B",
];
const PARTIAL: &str = "SELECT EXISTS(SELECT 1 FROM source WHERE state='reading' AND committed>0)";
const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Copy)]
struct Response {
    id: usize,
    at: i64,
    model: usize,
    counts: [u64; 4],
}

#[derive(Default)]
struct Reference {
    totals: Totals,
    conflict: bool,
    attribution: bool,
}

impl Reference {
    // No production calendar, parser, deduplication key, catalog or accumulator participates here.
    fn observe(&mut self, copies: &[Response], start: i64, end: i64) {
        let mut eligible = copies.iter().filter(|r| r.at >= end - 35 * DAY_MS);
        if !eligible.clone().any(|r| (start..end).contains(&r.at)) {
            return;
        }

        let first = eligible.clone().min_by_key(|r| r.at).unwrap();
        if eligible
            .clone()
            .any(|r| r.model != first.model || r.counts != first.counts)
        {
            self.conflict = true;
            return;
        }
        self.attribution |= eligible.any(|r| r.at != first.at);
        if first.at < start {
            return;
        }

        let [ordinary, reads, writes, output] = first.counts;
        let tokens = ordinary + reads + writes + output;
        let t = &mut self.totals;
        t.ordinary_input += ordinary;
        t.cache_reads += reads;
        t.cache_writes += writes;
        t.output += output;
        t.reasoning += output / 2;
        t.tokens += tokens;

        let [input_rate, read_rate, write_rate, output_rate]: [u128; 4] = match first.model {
            0 => [2_000_000, 200_000, 2_500_000, 10_000_000],
            1 => [100_000, 10_000, 125_000, 500_000],
            2 if writes == 0 => [2_500_000, 250_000, 0, 15_000_000],
            _ => return,
        };
        let input_price = u128::from(ordinary) * input_rate
            + u128::from(reads) * read_rate
            + u128::from(writes) * write_rate;
        let output_price = u128::from(output) * output_rate;
        let cost = if tokens - output > 272_000 {
            input_price * 2 + output_price * 3 / 2
        } else {
            input_price + output_price
        };

        t.priced_tokens += tokens;
        *t.trillionths.get_or_insert(0) += cost;
    }
}

fn generate(users: usize, starts: [i64; 3], end: i64) -> (Vec<Response>, [Reference; 3]) {
    // The local clock jumps at two elapsed hours on both New York transition dates.
    let [day, week, month] = starts;
    let boundaries = [
        day,
        week,
        month,
        end,
        end - 35 * DAY_MS,
        day + 5_400_000,
        day + 7_200_000,
        day + 9_000_000,
    ];
    let mut reference: [Reference; 3] = Default::default();
    let mut rows = Vec::new();

    for id in 0..users {
        let input = [0, 1, 271_999, 272_000, 272_001][id % 5];
        let reads = (id * 3137) as u64 % (input + 1);
        let writes = if id % 3 == 0 { 0 } else { (input - reads) / 2 };
        let row = Response {
            id,
            at: boundaries[(id / 3) % boundaries.len()] + (id % 3) as i64 - 1,
            model: (id / 5) % MODELS.len(),
            counts: [input - reads - writes, reads, writes, (id % 101) as u64],
        };
        let mut group = vec![row];
        if id % 2 == 0 {
            group.push(row);
        }
        if id % 7 == 0 {
            for at in [row.at - DAY_MS, row.at + DAY_MS] {
                group.push(Response { at, ..row });
            }
        }
        if id % 11 == 0 {
            let model = (row.model + 1) % MODELS.len();
            group.push(Response { model, ..row });
        }
        if id % 13 == 0 {
            let mut other = row;
            other.counts[3] += 1;
            group.push(other);
        }

        for (window, start) in reference.iter_mut().zip(starts) {
            window.observe(&group, start, end);
        }
        rows.extend(group);
    }

    (rows, reference)
}

fn write_shard(home: &Path, rows: &[Response], part: usize, archive: bool) {
    let owner = format!("11111111-0000-7000-a000-{part:012x}");
    let root = if archive {
        "archived_sessions"
    } else {
        "sessions/2024/01/01"
    };
    let folder = home.join(root);
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("rollout-2024-01-01T00-00-00-{owner}.jsonl"));
    let mut bytes = Vec::new();

    for row in rows {
        let [ordinary, reads, writes, output] = row.counts;
        let input = ordinary + reads + writes;
        let json = json!({
            "timestamp": Timestamp::from_millisecond(row.at).unwrap().to_string(),
            "type": "token_usage_record", "payload": {
                "thread_id": owner, "response_id": format!("{PRIVATE}-r{}", row.id),
                "account_id": format!("{PRIVATE}-account-{}-{part}", row.id),
                "model": MODELS[row.model], "message": PRIVATE,
                "thread_token_usage": {"total_tokens": 9_999_999},
                "usage": {
                    "input_tokens": input, "cached_input_tokens": reads,
                    "cache_write_input_tokens": writes, "output_tokens": output,
                    "reasoning_output_tokens": output / 2, "total_tokens": input + output
                }
            }
        });
        serde_json::to_writer(&mut bytes, &json).unwrap();
        bytes.push(b'\n');
    }

    if archive {
        let (head, tail) = bytes.split_at(bytes.len() / 2);
        let mut encoded = zstd::stream::encode_all(head, 1).unwrap();
        encoded.extend(zstd::stream::encode_all(tail, 1).unwrap());
        fs::write(path.with_extension("jsonl.zst"), encoded).unwrap();
    } else {
        fs::write(path, bytes).unwrap();
    }
}

fn replay(rows: &[Response], expected: &[Reference; 3], now: Timestamp, zone: &str, layout: usize) {
    let files = Fixture::new();
    let home = files.0.join(PRIVATE);
    let path = files.0.join("usage.sqlite3");
    let width = [rows.len(), 257, 389][layout];
    for (part, shard) in rows.chunks(width).enumerate() {
        let archive = layout == 2 || (layout == 1 && part % 2 == 1);
        write_shard(&home, shard, part, archive);
    }

    let open = || History::open(&home, &path, [37; 32], now, TimeZone::get(zone).unwrap()).unwrap();
    let mut worker = open();
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let pending = || db.query_row(PARTIAL, [], |r| r.get::<_, bool>(0)).unwrap();
    let mut interrupted = false;
    for _ in 0..100_000 {
        if !worker.busy() {
            break;
        }
        worker.step(now, || false).unwrap();

        // Restart only after a real, nonterminal checkpoint has reached SQLite.
        if !interrupted && pending() {
            drop(worker);
            worker = open();
            interrupted = true;
        }
    }

    assert!(interrupted && !worker.busy());
    for (actual, item) in worker.snapshot().iter().zip(expected) {
        let context = format!("{zone} layout {layout} {:?}", actual.period);
        let expected_gaps = usize::from(item.conflict) + usize::from(item.attribution);
        let gaps = &actual.gaps;

        assert_eq!(actual.totals, Some(item.totals), "{context}");
        assert_eq!(gaps.contains(&Gap::Conflict), item.conflict, "{context}");
        assert_eq!(
            gaps.contains(&Gap::Attribution),
            item.attribution,
            "{context}"
        );
        assert_eq!(gaps.len(), expected_gaps, "{context}");
    }

    drop(worker);
    drop(db);
    let wide: Vec<u8> = PRIVATE.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for entry in files.0.read_dir().unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let data = fs::read(path).unwrap();
            for secret in [PRIVATE.as_bytes(), wide.as_slice()] {
                assert!(!data.windows(secret.len()).any(|window| window == secret));
            }
        }
    }
}

fn compare(users: usize, zone: &str, times: &str, mut seed: u64) {
    let mut times = times
        .split_whitespace()
        .map(|s| s.parse::<Timestamp>().unwrap());
    let starts = std::array::from_fn(|_| times.next().unwrap().as_millisecond());
    let now = times.next().unwrap();
    let (mut rows, expected) = generate(users, starts, now.as_millisecond());

    replay(&rows, &expected, now, zone, 0);
    rows.reverse();
    replay(&rows, &expected, now, zone, 1);

    for i in (1..rows.len()).rev() {
        seed = seed.wrapping_mul(48_271).wrapping_add(1);
        rows.swap(i, (seed >> 32) as usize % (i + 1));
    }
    replay(&rows, &expected, now, zone, 2);
}

// Each line gives independently checked UTC instants for today, week, month and cutoff.
#[test]
fn cross_account_replay_at_new_year_and_a_fractional_offset() {
    let new_york = "2026-12-31T05:00Z 2026-12-25T05:00Z 2026-12-01T05:00Z 2027-01-01T04:30Z";
    let kathmandu = "2026-12-31T18:15Z 2026-12-25T18:15Z 2026-12-31T18:15Z 2027-01-01T04:30Z";

    compare(256, "America/New_York", new_york, 31);
    compare(256, "Asia/Kathmandu", kathmandu, 45);
}

#[test]
#[ignore = "Larger differential replay over 23-hour and 25-hour dates"]
fn many_accounts_and_both_dst_transitions() {
    let spring = "2027-03-14T05:00Z 2027-03-08T05:00Z 2027-03-01T05:00Z 2027-03-15T03:59Z";
    let fall = "2027-11-07T04:00Z 2027-11-01T04:00Z 2027-11-01T04:00Z 2027-11-08T04:59Z";

    compare(4_096, "America/New_York", spring, 23);
    compare(4_096, "America/New_York", fall, 25);
}

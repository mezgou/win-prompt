# Verification and performance

This is a reference for [targeted PR checks](../CHECKS.md) and [final acceptance](../ROADMAP.md#stable-release-checklist). Select only the rows relevant to an ordinary change. Attach sanitized evidence to the PR. Keep full release measurements tied to one artifact.

## Integration scenarios

| Case | Smallest useful experiment | Decision it unlocks |
| --- | --- | --- |
| 1 | Run a Win32 tray host and one widget with synthetic values. Exercise foreground transitions, Win+D, fullscreen, Explorer restart, transparent corners, mixed DPI and display removal. | Confirm [hybrid placement and input](03-windows.md). If desktop detection fails, prefer Compact and explicit expansion. If the clip captures outside clicks, test the documented layered fallback. |
| 2 | Drive a fake stdio server with real pipes, then test handshake and read-only requests against an explicitly connected CLI. Measure cold and warm starts and the resident cost of keeping a child idle. | Verify [protocol compatibility](04-codex.md) and whether short bursts minimize total CPU, peak memory and wakeups at the chosen cadence. |
| 3 | Replay generated plain and compressed history into an empty index. Interrupt commits, rename, copy, truncate and resume. | Prove [accounting](05-usage.md) and [storage](06-storage.md) agree with a simple offline reference. |
| 4 | Run all three together. Drag and switch periods throughout a large import, a stalled refresh and display changes. | Verify isolation. Tune scheduling, batch size and resource caches before adding features. |

A test must use a disposable data root and fabricated identifiers. Never copy a real transcript, OAuth link, screenshot containing account data or authentication cache into fixtures. Default tests run offline and do not invoke an installed Codex.

### Two-monitor drag acceptance

Use a disposable Windows profile with both data sources off and two test displays already at different scales. Record the Windows build, DPI, work areas, taskbar edges and foreground application. Keep physical observations separate from synthetic input.

1. With an editor focused, drag Compact across the boundary in both directions. Pause on each display, then release away from the edges. Check the same logical grip, unchanged focus and a single saved destination after reopening.
2. Repeat from the clear Expanded header. Check inward growth, the 12 DIP inset near an edge, release beyond 20 DIP and reachable controls. Cross the drag threshold and return to the start without clicking.
3. Cancel during movement and release. Check the previous placement on reopen. Lock the position, click Compact and reset placement. Verify that clicks work and the lock remains set.
4. In the approved lab only, remove the target display or interrupt the session during capture. Check cancellation without a click or a settings change and verify both forms on the remaining work area.

## Initial bounds

| Resource | Starting policy | Exceeding it |
| --- | --- | --- |
| CLI operation | 20 seconds for a refresh, five minutes for interactive sign-in, two seconds for graceful child exit | Cancel, close the owned job and reap. Preserve only eligible stale data. |
| RPC transport | 4 MiB per line, at most four requests outstanding, 8 MiB total queued bytes | Reject the burst and report an incompatible or damaged stream. |
| Local reader | 64 KiB input blocks, 8 MiB maximum JSONL line, one active archive decoder | Skip oversized lines with a coverage gap. Drop unusually large scratch buffers after use. |
| Zstandard stream | 32 MiB maximum decoder window, 512 MiB decoded per archive per pass | Stop, mark partial and suppress an unchanged failing source. |
| Local work slice | Yield after 256 records, 1 MiB consumed or about 10 ms, whichever comes first | Service cancellation, preferences and queries before the next slice. An incomplete frame may span slices. |
| Mailboxes | Eight queued commands per worker, 32 small UI completions in total, one replaceable progress value per source | Coalesce redundant work. Preserve terminal outcomes and give cancellation its own signal. |

Implement bounds before allocating from untrusted sizes. A batch that hits a limit mid-record may checkpoint only previous complete records. Decoder calls, synchronous filesystem operations and SQLite commits can exceed a time slice. Measure the longest uninterruptible step separately.

## Correctness matrix

| Layer | Required checks |
| --- | --- |
| Account | Zero, one, two and additional windows. Weekly-only Pro, missing durations, credits-only, finite and unlimited spend, unfamiliar plans, API key, unsupported provider, conflicting account IDs, optional methods missing and negative or extreme timestamps. |
| Time and policy | Fake wall and monotonic clocks. Test repeated past reset, offline expiry, server backoff, suspend, 23- and 25-hour days, local midnight, leap day, month rollover and a zone change during a query. |
| Process | Split frames at every byte boundary. Interleave replies and notifications. Stall stderr and stdout. Simulate broken stdin, login cancellation, rejected redirects, job assignment failure and a descendant holding a pipe. Verify no unrelated process is terminated. |
| Accounting | Start with the [14,600-token example](05-usage.md). Duplicate or reorder inputs, change batch boundaries, fork threads and replay after a crash. Check idempotence, conflicts, missing models, zero usage, cache writes, pricing gaps and arithmetic overflow. |
| Persistence | Kill before and after each commit, fill the disk, remove a watch root, overflow the watcher, replace a file with one of identical size, open a newer schema and revoke consent mid-scan. Verify cursor consistency and cleanup. |
| Index revisions | Verify both revision columns even when singleton metadata is damaged. Combine an older main file with committed WAL frames, a truncated higher header, unknown encodings and a hot rollback journal. Check the key, all protected bytes and the absence of unexpected sidecars after startup and explicit removal. |
| Archive recovery | Use a Windows byte-range lock after a committed slice. Retry with unchanged bytes on refresh and after restart. Interrupt a replay, include an incomplete last line and a separate invalid record. Require exact totals, bounded gap rows and no timer. A broken or over-budget stream must stay suppressed. |
| Presentation | Test keyboard-only tray activation, temporary expansion, focus retention in an editor, high contrast, text scaling, reduced motion, device loss, session lock and monitor hot-unplug. Inspect the UI Automation tree. |
| Privacy | Seed inputs with unique secret-looking sentinels. Inspect settings, index, temporary files, diagnostics and error output. Only permitted data may cross a boundary. |
| Settings revision | Create, edit in place, delete, replace with identical bytes and substitute a future version during a save, reset or cleanup. Require source cancellation, intact replacement bytes and fresh confirmation. Test locked files, pending removal, late replies and failed reset retries. |
| Account and consent | Omit the account field or contradict explicit null at each identity check. Require no browser handoff. Cancel a request queued behind a previous child, suppress an already hidden widget and reject stale confirmations. |

Run reducer and parser unit tests in the library. Use a disposable executable harness for process-level tests. Keep a versioned [live account compatibility table](../verification/account-compatibility.md) with CLI build, provider, Windows build, observed optional methods, fixture revision and date. Require a real smoke test for each claimed platform and authentication path.

## Targeted commands

Choose from the examples below for the issue at hand. Run interactive checks separately on an unlocked Windows 11 desktop. The native settings test uses a private desktop and disposable directory. The Compact input tests use a private desktop. The display notification case needs a second display beside the midpoint of a primary edge, even at equal DPI. The workload keeps a synthetic local history index open. The pricing unit tests use offline fixtures.

```powershell
cargo test --locked --lib runtime::workers::tests::preferences::
cargo test --locked --lib runtime::ui::compact:: -- --ignored --test-threads=1
cargo test --release --locked --lib runtime::ui::settings::settings_review_round_trip -- --ignored --exact --test-threads=1
cargo test --release --locked --lib runtime::ui::automation::external::external_client_operates_the_widget -- --ignored --exact --test-threads=1
cargo test --release --locked --lib runtime::workers::tests::preferences::benchmark::replace_while_watching -- --ignored --exact --nocapture --test-threads=1
cargo test --release --locked --lib runtime::sync::tests::account_refresh_resources -- --ignored --exact --nocapture --test-threads=1
cargo test --release --locked --lib runtime::response::loaded_tray -- --ignored --exact --nocapture --test-threads=1
python -B -m unittest discover -s tools -p test_check_pricing.py
```

For focused widget fixes, use [`sample_transition_smoke`](../CHECKS.md#compact-and-expanded-smoke-check) to check settled window bounds. The 5,000-transition `sample_transitions` workload tracks resource trends. Its `geometry_ms` measures time to the first observed change in window height, including polling delay. It cannot tell when a frame reached the display.

Exercise retention on disposable histories. In the first command include both a real local worker opening an old index and quarantine expiry. Each must wait at least five seconds. The second command exercises the actual worker deadline in a generated 50,000-response import. Record the initial inventory and clock hold (`hold_us`) separately from the confirmed reconciliation and deletion (`prune_us`). Keep coverage pending through repeat clock and time zone signals and verify that rolling back before confirmation restores previously observed usage.

```powershell
cargo test --release --locked --lib -- calendar_notifications_cannot_release quarantine_expiry_wakes_an_idle_worker --ignored --nocapture --test-threads=1
cargo test --release --locked --lib dense_history_with_live_appends_and_pruning -- --ignored --nocapture --test-threads=1
```

For decoder, migration or rollback changes, use the [history upgrade protocol](../verification/history-upgrade.md). A clean-machine installation check remains separate.

For the settings workload, start timing immediately before the external rename. Stop when the reducer reports the conflict, with the old history plan and values gone. Check handles at both ends of each 100-event series after reopening the index. Discard the warm-up series and report median and worst p95 over five more series. This excludes painting and the time a user spends deciding. The tray workload measures native message round trips and append delivery. Measure [input to the first changed frame](../verification/first-frame.md) separately on a private test display.

The offline `account_refresh_resources` check runs 100 warm-up refreshes and five batches of 100 against a fake CLI over real pipes. Compare [allocated and committed bytes](https://learn.microsoft.com/en-us/windows/win32/api/heapapi/ns-heapapi-heap_summary) on the host's default heap separately from process-wide private commit and private working set. The test rejects uninterrupted growth in either process measure and checks handles and threads after each batch.

For CLI performance work, select a diagnostic below with an installed signed Codex CLI. They set up disposable signed-out profiles with ephemeral credentials. The short check exercises two requests. The compressed five-minute series exercises twelve requests at 25-second intervals. Report worker and child CPU, peak job memory and child cleanup. Neither series establishes normal connected-account behavior or idle cost.

```powershell
cargo test --release --locked --lib runtime::sync::tests::active::signed_out_smoke -- --ignored --exact --nocapture --test-threads=1
cargo test --release --locked --lib runtime::sync::tests::active::signed_out_five_minutes -- --ignored --exact --nocapture --test-threads=1
```

Check which executable an integration harness launches. Cargo can replace the top-level executable when compiling tests with development features. Record the SHA-256 of the locked release build. After building the test harnesses, rebuild with `cargo build --release --locked` and check the version and hash again. For evidence about that exact image, verify the harness's compiled executable path, invoke the built harness directly and recheck the hash after exit.

## Performance gates

Measure release binaries built with the [pinned toolchain](08-rust.md). Compare the same Windows 11 build, display scale, refresh rate, power mode, input fixture and GPU driver. Use a fixed test desktop and repeat with moving content behind the window. Collect at least five runs after a warm-up. Record both median and worst run. For event latency, collect at least 100 events and report p95.

| Scenario | Initial acceptance target |
| --- | --- |
| Quiescent visible widget, ten minutes | Mean WinPrompt CPU below 0.1% of one logical processor. No app-driven frame loop. No repeated scans of unchanged history. |
| Hidden, no input, ten minutes | No scheduled account reads, graphics submissions or periodic foreground checks. Explain every app timer wake. |
| Warm idle after indexing and CLI exit | Aim for at most 30 MiB private working set for WinPrompt. Report private committed bytes separately. |
| Launch with a slow CLI | Tray usable within 500 ms on reference hardware. No authentication dependency for the first local result. |
| Interaction during a large scan | p95 time from input to first changed frame below 50 ms. No blocking on a worker or CLI response. |
| 1,000 presentation transitions and 100 refreshes | No sustained growth in handles, visual objects, worker count or private bytes after settling. No remaining owned CLI after cleanup. |
| One append to a large existing history | Read proportional to the new bytes and bounded checkpoint verification. Publish within two seconds of a normal notification outside backfill. |

Long idle and hourly traces are deferred. [Record pending evidence](../CHECKS.md#stop-conditions) until the owner schedules them or adjusts the release criteria.

Use [Windows Performance Recorder](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-recorder) and [Windows Performance Analyzer](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/windows-performance-analyzer) for CPU time, wakeups, graphics and I/O. Compute one-core utilization as process CPU time divided by wall time. Report the WinPrompt process, Codex process tree, and change in desktop compositor GPU work separately. Include total CPU time and peak combined memory over a realistic hour with refreshes. A low idle reading can conceal an expensive repeated CLI launch.

Keep raw traces private. Record fixture revision, byte counts, cold versus warm cache, build flags and anonymized summary values with each decision. Investigate regressions before changing a budget.

---

[Architecture overview](README.md) · [Next · Rust](08-rust.md)

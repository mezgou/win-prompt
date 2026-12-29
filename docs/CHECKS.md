# Select checks by change

Start with the issue. During iteration use the smallest reproducer. On the final relevant revision run each applicable check once. If the default suite includes the regression, count it once. Verify test names and match counts. Zero matches prove nothing.

| Change | Evidence |
| --- | --- |
| Docs, templates or labels only | Check affected links, anchors, paths, examples and consistency. Inspect rendered output where relevant. Skip Cargo. |
| Rust, build, dependencies or native resources | Run the Rust baseline below. Add only affected cases from the next rows. |
| Pricing tool or tables | `python -B -m unittest discover -s tools -p test_check_pricing.py`. Include Rust for shipped prices or accounting. |
| Desktop, rendering, input or accessibility | Select affected [visual cases](design/07-review.md), lifecycle or UI Automation. Use synthetic data. Report physical coverage separately. |
| Account, storage or history | Check affected consent, failure and recovery paths on disposable profiles. Add [upgrade cases](verification/history-upgrade.md) for compatibility risk. |
| Performance claim | Measure the named workload in release mode. Compare equivalent base and head runs. Report fixture, environment, medians, worst and relevant p95 against the [budgets](architecture/07-verification.md#performance-gates). |
| Version or release candidate | Follow [versioning](VERSIONING.md) and the [seven release criteria](ROADMAP.md#stable-release-checklist) on one identified candidate. |

## Rust baseline

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --quiet
```

Skip a separate `cargo check`, release build or second test profile unless it verifies a distinct requirement. Use `cargo test --locked --lib <filter>` for iteration. Multiple libtest filters go after `--`. Check the named test's source for ignored, serialized or release-only requirements.

Reuse a private Cargo cache for the same trusted checkout. For example, set `$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'WinPrompt-Dev\cargo\main-checkout'` in that shell. Separate concurrent checkouts. Use fresh output for release evidence. Avoid global configuration, unrelated cache cleanup and copying build trees.

## Compact and Expanded smoke check

After a focused change to widget resizing, motion or anchoring, run one short sequence on an unlocked Windows 11 desktop with Explorer. Use standard text size and enough work area for the full Expanded card. Keep the foreground, pointer and display settings fixed.

```powershell
cargo test --release --locked --test performance sample_transition_smoke -- --ignored --exact --test-threads=1 --nocapture
```

Expect one test. It runs 20 expand/collapse pairs in one disposable `--sample standard` process. The first expansion checks the settled shape and bottom-right anchor. Later expansions must match that rectangle. Every collapse must restore the original Compact rectangle.

The target is under a minute from launch through clean exit and tray icon removal, excluding compilation. This check cannot establish [long-run memory stability or first-frame latency](architecture/07-verification.md#performance-gates).

## Stop conditions

- Select an ignored test by exact name when possible. Never run all opt-ins by default. Use `sample_smoke` for launch and visibility, `sample_exit_after_resize` for rapid exit and `sample_transition_smoke` for settled geometry. Reserve `sample_transitions` for sustained resource or anchor risk and scheduled release work.
- Keep routine diagnostics short, usually within five minutes. Account for warm-ups and samples already inside a harness. Do not wrap an internal series in another loop. Long idle and hourly traces remain deferred pending owner direction.
- Repeat affected checks for changed inputs, a failure under investigation, a distinct profile or a required sample count. Reuse earlier evidence only when code, fixtures, features, environment and build inputs match. Name the SHA. Never substitute a previous build for final candidate evidence.
- Keep output concise. Report commands, counts and outcomes once in the PR. Expand only failures or disputed measurements. Keep raw logs private. Do not loop until green or weaken assertions. Missing lab access stays open.

[Specialized checks](architecture/07-verification.md) · [Test and dependency audit](verification/test-audit.md)

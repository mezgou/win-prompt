# Select checks by change

Read the issue's acceptance criteria. Specific checks in the issue supplement the rows below. Use the smallest reproducer during development. Verify the final revision once and record the result in the PR. A repeated check needs a reason such as changed inputs, a failure, a different build profile or a specified sample count.

| Change | Evidence for this PR |
| --- | --- |
| Docs, templates or labels only | Check affected links, paths, examples and consistency. Inspect rendered output where relevant. Skip Rust builds. |
| Rust, build, dependencies or native resources | Run the baseline below plus the named regression. An included default test counts once. |
| Pricing tool or tables | Run `python -B -m unittest discover -s tools -p test_check_pricing.py`. Include Rust tests when shipped prices or accounting change. |
| Desktop, input, rendering or accessibility | Select affected [visual cases](design/07-review.md), native lifecycle or UI Automation. Use synthetic data. Report physical checks separately. |
| Storage, account or history | Prove affected consent, failure and recovery paths using disposable profiles. Add a compatibility run only for format or upgrade risk. |
| Performance claim | Measure the named workload in release mode. Record environment, input, baseline, median, worst and relevant p95. Preserve [budgets](architecture/07-verification.md#performance-gates). |
| Version or final candidate | Follow [versioning](VERSIONING.md). The full [acceptance matrix](ROADMAP.md#stable-release-checklist) belongs to one final candidate. |

## Rust baseline

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --quiet
```

Use `cargo test --locked --lib <filter>` for a focused iteration. Check that the intended test actually ran. For several libtest filters, pass them **after** `--`. An ignored test needs explicit selection and any environment listed in its source.

On a trusted local checkout, reuse a private build directory between related runs. For example, set `$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'WinPrompt-Dev\cargo\main-checkout'` in the working shell. Use a separate directory for each concurrent checkout and a fresh one for final release evidence. Avoid global configuration, unrelated cache cleanup and stale timestamps after copying sources.

## Optional tools for the [pre-release audit](https://github.com/mezgou/win-prompt/issues/12)

Start with `git ls-files`, `rg`, `cargo tree --locked -d`, `cargo tree --locked -e features` and `cargo test --locked -- --list`. Listing compiles test targets. It does not execute test cases. Inventory manual and ignored checks separately. A duplicated transitive package may serve different targets or features.

| Question | Optional tool and limit |
| --- | --- |
| Unused direct dependencies? | [cargo-machete](https://github.com/bnjbvr/cargo-machete). Verify build scripts, renamed crates, feature flags and dev targets by hand. |
| Which code did a test actually exercise? | [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov). Use a separate coverage build. A shared line alone cannot prove two tests are equivalent. |
| Would the assertions catch a change? | [cargo-mutants](https://mutants.rs/). Sample a small disputed module. Avoid a repository-wide campaign. |
| Where did executable size grow? | [cargo-bloat](https://github.com/RazrFalcon/cargo-bloat). Compare the same Windows target and release profile. Confirm actual file size separately. |
| Would a different test runner save time? | [cargo-nextest](https://nexte.st/docs/running/). Compare wall time and isolation with the default harness first. Keep doctests and serialized native cases explicit. |

These are developer options. Do not install them by default, add them to the application or make them gates for a small fix.

## Stop conditions

- Never run every ignored test by default. Long idle and hourly runs are deferred pending owner direction. Short active diagnostics, usually up to five minutes, only answer their own question.
- Reuse evidence only when the relevant code, fixtures, features, environment and build inputs match. Name the previous SHA. Repeat affected checks on changes. Preserve independent release gates even when a local check is green.
- Record the case, expected and actual outcome, command, revision and any unverified requirement. Missing lab access stays open. Investigate failures. Never loop until green or weaken assertions to shorten a run.

# Test and dependency review

Use this reference for an assigned audit or a disputed test. The [first inventory](https://github.com/mezgou/win-prompt/pull/23) found two duplicate registrations. It retained every distinct assertion. Before removing a case, name its replacement and compare failure paths, fixtures and isolation.

Start with `git ls-files`, `rg`, `cargo tree --locked -d`, `cargo tree --locked -e features` and `cargo test --locked -- --list`. Listing compiles test targets. It does not execute test cases. Inventory manual and ignored checks separately. A duplicated transitive package may serve different targets or features.

| Question | Optional tool and limit |
| --- | --- |
| Unused direct dependencies? | [cargo-machete](https://github.com/bnjbvr/cargo-machete). Verify build scripts, renamed crates, feature flags and dev targets by hand. |
| Which code did a test actually exercise? | [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov). Use a separate coverage build. A shared line alone cannot prove two tests are equivalent. |
| Would the assertions catch a change? | [cargo-mutants](https://mutants.rs/). Sample a small disputed module. Avoid a repository-wide campaign. |
| Where did executable size grow? | [cargo-bloat](https://github.com/RazrFalcon/cargo-bloat). Compare the same Windows target and release profile. Confirm actual file size separately. |
| Would a different test runner save time? | [cargo-nextest](https://nexte.st/docs/running/). Compare wall time and isolation with the default harness first. Keep doctests and serialized native cases explicit. |

These are developer options. Do not install them by default, add them to the application or make them gates for a small fix.

Keep experiments local. Summarize evidence in the PR and return to the [normal checks](../CHECKS.md).

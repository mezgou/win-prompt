# Versioning WinPrompt

Use [SemVer](https://semver.org/spec/v2.0.0.html) and assess the net public change. Include platform and CLI support, launch behavior, consent, data handling, accounting and settings compatibility. An internal API or rebuildable index alone is private.

| Combined change | Beta 0.x | Stable |
| --- | --- | --- |
| Incompatible public change | Minor | Major |
| New capability or public deprecation | Minor | Minor |
| Compatible fix, security correction or measured performance improvement | Patch | Patch |
| Documentation, tests, tooling or equivalent refactoring alone | Unchanged | Unchanged |

## Task PRs

State the proposed impact and any migration in the PR. Keep version files unchanged unless the task specifically prepares a version. This lets several PRs share a base without competing version edits. A merged task closes its issue. A release decision is separate.

## Version PR

1. From current `origin/main`, locate the last actual package version change using `git log --first-parent -p -- Cargo.toml`. Review all integrated changes since that point, including reverts. Increase the highest applicable component once and reset lower components. Do not bump twice after a retry.
2. Open a dedicated topic branch under the same [review rules](COMMITS.md). Set only `[package].version` in `Cargo.toml`. Run `cargo check --offline` and review the local package entry in `Cargo.lock`. Keep dependency updates separate. Run `.\tools\Check-Version.ps1 -UpdateReadme` and confirm the adjacent phase. Preserve the README description and Features. Replace the short [checkpoint](PROGRESS.md) at handoff.
3. Run the [Rust baseline](CHECKS.md#rust-baseline) on the final tree. Build with `cargo build --release --locked`. Run `.\tools\Check-Version.ps1`. Verify the Windows file and product strings, numeric `major.minor.patch.0` resources, x64 executable hash and relevant upgrade path. Include evidence and migration notes with `chore(release): prepare X.Y.Z`.
4. Keep a proposed 1.0.0 in a draft PR until the [release checklist](ROADMAP.md#stable-release-checklist) has evidence for one candidate and the owner selects it. The owner reviews and merges. Reconcile the merged source, tested artifact and checksums before any separately authorized tag or GitHub Release. Approval of a PR alone gives no authority to publish.

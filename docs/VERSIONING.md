# Versioning WinPrompt

[Latest published release](https://github.com/mezgou/win-prompt/releases/latest) · [Planned milestones](https://github.com/mezgou/win-prompt/milestones)

## Task PRs

Give one proposed impact for the combined public change. Keep the package version and [checkpoint](PROGRESS.md) unchanged on ordinary tasks. The root README requires explicit owner direction. Mention any migration, rollback risk and user-visible compatibility impact. A milestone is a plan. Reassess it when scope changes.

| Net effect under [SemVer](https://semver.org/spec/v2.0.0.html) | Impact |
| --- | --- |
| Compatible correction, security fix or measured performance improvement | Patch |
| New capability or public deprecation | Minor |
| Incompatible public change | Major |
| Docs, tests, tooling or equivalent refactoring alone | Unchanged |

Consider Windows and CLI support, launch behavior, consent, data handling, accounting and settings. An internal API or rebuildable index alone is private. Document a required rebuild and what it can recover.

## Version PR

1. Only start on an explicit owner request. Compare current `origin/main` with the latest published tag and review all integrated changes, reversions and open blockers. Select the highest applicable change once. Avoid a bump for a retry or a documentation-only cycle.
2. Follow [delivery](COMMITS.md). Reconcile any owner restrictions on README edits before preparing the version. Update `[package].version` in `Cargo.toml`, run `cargo check --offline` and check that only the local package entry changed in `Cargo.lock`. Keep dependency updates separate. Use `.\tools\Check-Version.ps1 -UpdateReadme` only when authorized. Preserve the description. Review phase wording separately because the tool verifies only the numeric label.
3. Run the [Rust baseline](CHECKS.md#rust-baseline), locked release tests and applicable [acceptance checks](ROADMAP.md#stable-release-checklist). After integration builds run `cargo build --release --locked` and `.\tools\Check-Version.ps1`. Follow [staging](STAGING.md). Record the tested tree, EXE and package hashes. Use `chore(release): prepare X.Y.Z`.
4. Keep an incomplete candidate in draft. Give the owner results for all seven criteria and explicit gaps. Stop at review. Before any separately authorized publication reconcile the merged tree, tested image, checksum list and notes. Approval alone never authorizes a tag or upload.
5. At handoff replace the short checkpoint with the actual status. A published release must be identifiable without rewriting the task instructions. Do not edit shipped assets in place.

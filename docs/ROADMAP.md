# WinPrompt release planning

[Open milestones](https://github.com/mezgou/win-prompt/milestones) · [Agent queue](https://github.com/mezgou/win-prompt/issues?q=is%3Aissue%20is%3Aopen%20label%3Aagent%20-label%3Alab%20-label%3Arelease%20-linked%3Apr%20sort%3Acreated-asc) · [Latest release](https://github.com/mezgou/win-prompt/releases/latest)

## Plan each cycle

1. Use one GitHub milestone per proposed version. Keep future proposals out of the automatic queue. For each accepted correction write one [issue](../.github/ISSUE_TEMPLATE/task.md) with a reproducer, paths, acceptance and a focused check. Link blocking issues in GitHub. Include the numbers in the issue so a reader can verify them without the dependency panel.
2. Choose a priority and one route. Use `agent` for work a development checkout can verify, `lab` for dedicated hardware, virtual machines or accounts and `release` for the owner-led candidate. `Effort S` is a local change, `M` covers related cases and `L` needs a wider comparison or several stages. Effort does not set priority.
3. Use [one PR per task](COMMITS.md). Keep [checks](CHECKS.md) local to the risk. Store evidence on the PR. Keep open questions and follow-ups as issues. A new task needs no edit to this page or the session prompt.
4. Before preparing the candidate, review every open item including late additions. Reassess [version impact](VERSIONING.md), audit changed tests and dependencies and link release blockers. An owner-approved deferral stays visible with a tracking issue. Record the decision separately from the result.
5. The owner selects the tested build and controls merge and publication. Reconcile the published tag, checksums and [checkpoint](PROGRESS.md). Close a completed milestone after resolving its issues or explicitly rescheduling them. Never close outstanding work just to clear a milestone.

## Stable release checklist

- [ ] **Compatibility** — Document supported Windows builds, architectures, Codex CLI versions and authentication paths. Smoke-test every advertised combination. Explain upgrade and recovery steps.
- [ ] **Correctness** — Pass the [verification matrix](architecture/07-verification.md). Verify quota windows come from the service, stale limits stay with the correct account and accounting matches the reference after replay.
- [ ] **Privacy** — Verify independent consent, sign-out, local data removal and sanitized diagnostics. Confirm tests and release artifacts contain no credentials or real conversations.
- [ ] **Experience** — Validate Compact, Expanded, tray and recovery flows on Windows with keyboard, Narrator, high contrast, reduced motion and varied DPI. Verify the default surface and opaque fallback.
- [ ] **Performance** — Record release-build idle, memory, launch, latency, incremental indexing and leak measurements under the [measurement protocol](architecture/07-verification.md). Resolve regressions and document any accepted deviations.
- [ ] **Delivery** — Pass locked checks and test a clean Windows install, upgrade, rollback and removal. Verify the binary's embedded version, resources and dependencies against the candidate commit.
- [ ] **Decision** — Record the tested commit, remaining limitations, user-facing changes and explicit stable release decision. Recheck the final versioned build before tagging or distributing it.

Keep evidence concise. For each run record the candidate hash, environment, case, expected and observed result, and any unresolved failure. Store only sanitized summaries. A planned test or an HTML preview alone cannot close a native check.

Long idle and hourly diagnostics are deferred. Keep missing evidence open until the owner schedules the check or explicitly revises the acceptance criteria. Only the owner can merge. A separate explicit instruction is required for public release.

[Checkpoint](PROGRESS.md) · [Versioning](VERSIONING.md) · [Verification reference](architecture/07-verification.md)

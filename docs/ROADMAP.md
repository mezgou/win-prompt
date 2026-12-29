# WinPrompt 1.0

The [1.0.0 milestone](https://github.com/mezgou/win-prompt/milestone/1) tracks work and dependencies. [Task checks](CHECKS.md) cover each PR. Finish the code and test audit before preparing the final release candidate. Keep one reviewable release PR and one evidence record per candidate.

## Work by outcome

| Work | Review |
| --- | --- |
| Permissions and identity | [Windows startup](https://github.com/mezgou/win-prompt/issues/2) · [Account and privacy](https://github.com/mezgou/win-prompt/issues/5) |
| Correct local totals | [Record shapes](https://github.com/mezgou/win-prompt/issues/3) · [Commit failures](https://github.com/mezgou/win-prompt/issues/4) · [Long steps](https://github.com/mezgou/win-prompt/issues/8) |
| Native experience | [Quota disclosure](https://github.com/mezgou/win-prompt/issues/6) · [Drag across displays](https://github.com/mezgou/win-prompt/issues/7) |
| Distribution | [Package and prerequisites](https://github.com/mezgou/win-prompt/issues/9) |
| Dedicated lab | [First visible frame](https://github.com/mezgou/win-prompt/issues/10) · [Local package rehearsal](https://github.com/mezgou/win-prompt/issues/11) |
| Final review | [Code and test audit](https://github.com/mezgou/win-prompt/issues/12) → [Owner-led candidate](https://github.com/mezgou/win-prompt/issues/13) |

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

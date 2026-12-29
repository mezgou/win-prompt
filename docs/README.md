# Working on WinPrompt

Start with [one issue](https://github.com/mezgou/win-prompt/milestone/1). Use the paths it names. This is a lookup table. Read a section when it affects the change.

| Question | Read first |
| --- | --- |
| Which checks apply? | [Fast path and exceptions](CHECKS.md) |
| What goes into a PR? | [Delivery](COMMITS.md) · [Version policy](VERSIONING.md) |
| How do I install, recover or inspect the x64 build? | [Windows guide](DISTRIBUTION.md) · [Staging and dependencies](STAGING.md) |
| Where does this code belong? | [Module map](architecture/01-codebase.md#module-ownership) · [Rust style](CODE_STYLE.md) |
| Who owns state, cancellation and timing? | [Runtime](architecture/02-runtime.md) · [Windows host](architecture/03-windows.md) |
| How do account reads and consent work? | [CLI protocol](architecture/04-codex.md) · [Persistence](architecture/06-storage.md) |
| How do local usage, pricing and replay work? | [Usage rules](architecture/05-usage.md) · [Price catalog](../resources/pricing/README.md) |
| What should users see and hear? | [Design index](design/README.md#design-specification) · [Interaction](design/05-interaction.md) |
| Which native constraint applies? | [Toolchain and safety](architecture/08-rust.md) · [Architecture](architecture/README.md) |
| What blocks stable delivery? | [Checkpoint](PROGRESS.md) · [Seven release gates](ROADMAP.md) · [Verification reference](architecture/07-verification.md) |

Keep issue status, acceptance results and follow-ups on GitHub. Update a reference when its contract changes. Never copy a chat transcript, private account data or a full build log into the repository.

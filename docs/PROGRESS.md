# Release checkpoint

Use [open issues](https://github.com/mezgou/win-prompt/milestone/1) for remaining work and [pull requests](https://github.com/mezgou/win-prompt/pulls) for work under review. [Cargo.toml](../Cargo.toml) on `main` determines the current version. Update this page at a version handoff only. Replace the summary instead of appending run logs.

## 1.0.0 · Windows 11 x64 release candidate

[Owner review](https://github.com/mezgou/win-prompt/issues/13) · [Release criteria](ROADMAP.md#stable-release-checklist) · [Compatibility and recovery](DISTRIBUTION.md)

### Changes since [0.3.1](https://github.com/mezgou/win-prompt/commit/99804ffedfb9c71628eebdaf6f65a92d12cafefe)

- WinPrompt discards queued account replies after you revoke access. Local history keeps its own permission.
- Startup retries recheck the registered command and Windows approval. Moving the app cannot take over an older startup entry.
- Hover over Compact to read quota and balance details. The tray keeps whole values together. The widget keeps its place under the pointer when you drag it between displays.
- History imports and expiry adapt their batch sizes to pending updates. Malformed positional records now leave a coverage gap instead of inflating totals. Prices are unchanged.

V1 settings and SQLite schema 1 remain compatible. **Decoder 2 indexes need a confirmed rebuild.** Read the [upgrade and rollback instructions](DISTRIBUTION.md#update-move-or-remove) before replacing the package. Records missing from the source folder cannot be recovered.

The version is proposed for review. Stable support and publication remain pending.

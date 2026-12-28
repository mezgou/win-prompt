# Release checkpoint

Use [open issues](https://github.com/mezgou/win-prompt/milestone/1) for remaining work and [pull requests](https://github.com/mezgou/win-prompt/pulls) for work under review. [Cargo.toml](../Cargo.toml) on `main` determines the current version. Update this page at a version handoff only. Replace the summary instead of appending run logs.

## 0.3.1 · Windows 11 beta

[Version commit](https://github.com/mezgou/win-prompt/commit/99804ffedfb9c71628eebdaf6f65a92d12cafefe) · [Changes since 0.3.0](https://github.com/mezgou/win-prompt/compare/92b74d1...99804ff) · [Release criteria](ROADMAP.md#stable-release-checklist)

The native widget supports Codex quota reads, optional local history and API cost estimates. The beta protects newer indexes, delays expiry after clock jumps and retries temporary archive read failures. V1 settings, schema 1 and decoder 2 remain compatible.

Prior checks covered 394 default Rust tests per profile, 10 offline pricing tests, native samples, signed-out CLI 0.180.0 and synthetic data upgrades. These results belong to the beta. Authenticated access, physical accessibility and display tests, performance on the shipped image, clean installation and the final decision still require release evidence. No stable publication.

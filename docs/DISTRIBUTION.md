# WinPrompt on Windows 11

WinPrompt is an unpackaged x64 desktop app for a standard Windows account. This beta has no installer, service or automatic updater.

## Before you start

Clean installation and recovery remain unverified. These test targets follow [Windows servicing dates](https://learn.microsoft.com/en-us/windows/release-health/windows11-release-information) as of 29 December 2026.

| Windows 11 x64 | Validation target |
| --- | --- |
| 24H2 (26100) | Oldest serviced build to test for Enterprise and Education. |
| 25H2 (26200) | Oldest serviced build to test for Home and Pro. |
| 26H2 (26300) | Development host only. Test each intended edition separately. |

Other builds, including device-specific 26H1, need separate validation. There is no compatibility claim for Windows 10, x86, ARM64 or emulation.

1. In PowerShell, from the package folder, compare `(Get-FileHash .\win-prompt.exe -Algorithm SHA256).Hash` with the digest from a trusted source. A hash alone cannot identify the publisher. Stop on a mismatch or Windows trust warning.
2. Keep the executable, this guide, `LICENSE`, `THIRD-PARTY-NOTICES.txt` and `COPYRIGHT-library.html` together in a fresh private folder such as `%LOCALAPPDATA%\Programs\WinPrompt`. Launch `win-prompt.exe` normally.

**Missing VCRUNTIME140.dll?** Install or repair Microsoft's [latest supported Visual C++ v14 Redistributable for x64](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170), at least as recent as the app's build tools. For [Universal CRT](https://learn.microsoft.com/en-us/cpp/windows/universal-crt-deployment?view=msvc-170) or system component errors, use Windows Update. Ask IT if repair needs elevation. Never download individual DLLs or elevate WinPrompt.

## Choose what to connect

The widget and tray work without Codex CLI. The two permissions are independent.

- **Enable local history…** counts tokens across all accounts in one existing local Codex home (`CODEX_HOME` or the default `%USERPROFILE%\.codex`). It reads `sessions` and `archived_sessions` and estimates costs using embedded prices. No CLI or sign-in is required. Review a changed folder before resuming.
- **Connect to Codex…** requires a separate [Codex installation](https://developers.openai.com/codex/cli/). WinPrompt looks only at `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe`, checks the OpenAI signature and ignores PATH and shell wrappers. It probes stable 0.x versions from 0.180.0. Quotas require a compatible CLI, the same home, the built-in OpenAI provider and ChatGPT sign-in. API keys provide no subscription quotas. If unavailable, repair or update the official installation and choose **Retry**.
- **Disconnect from Codex** drops account permission and in-memory replies. Codex stays signed in and local history keeps its own setting.

## Update, move or remove

Keep `%LOCALAPPDATA%\WinPrompt` private. It holds `settings.json` with saved permissions, `instance.lock` and, with history enabled, `index.key` and `usage.sqlite3`. The unencrypted index stores up to 35 days of counts, dates, models and coded identifiers. It excludes prompts and responses.

**Update or roll back.** Choose **Exit WinPrompt** in the tray. Keep the previous verified package. Replace the whole package at the same path and restart. Startup and private files stay in place. Prices can change. If an older build rejects newer settings or an index, return to the compatible build without resetting or clearing data. The protected key depends on the original file and directory identities. A profile copy may be unusable.

**Before moving or uninstalling**, turn off **Start with Windows** in the old copy and verify it is off. A new path cannot take over the old command. If already moved, restore the trusted copy at the original path to disable startup. For a Windows-disabled, blocked, occupied or unreadable entry use **Recheck startup**. A stale entry can remain. Leave it and Windows policy alone.

**To erase history**, choose **Disable and clear local history…** or **Clear saved history data…** before exiting. Wait for removal of the index, sidecars, quarantined copy and key. Use **Retry cleanup** or **Retry saving settings** on failure. Only records still in Codex can be rebuilt.

**Move or uninstall.** Choose **Exit WinPrompt**, then move or remove only the app package. After moving, opt into startup again if desired and allowed. Reinstalling can resume saved permissions. To forget them too, complete history cleanup first, then remove the remaining WinPrompt settings and lock file after exit. Leave unfamiliar files, Codex data, credentials and shared runtimes untouched.

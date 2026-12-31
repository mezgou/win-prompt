# WinPrompt on Windows 11

WinPrompt is an unpackaged x64 desktop app for a standard Windows account. The [portable release](https://github.com/mezgou/win-prompt/releases/latest) has no installer, service or automatic updater.

## Before you start

Clean installation and recovery remain unverified. These test targets follow [Windows servicing dates](https://learn.microsoft.com/en-us/windows/release-health/windows11-release-information) as of 29 December 2026.

| Windows 11 x64 | Validation target |
| --- | --- |
| 24H2 (26100) | Oldest serviced build to test for Enterprise and Education. |
| 25H2 (26200) | Oldest serviced build to test for Home and Pro. |
| 26H2 (26300) | Development host only. Test each intended edition separately. |

Other builds, including device-specific 26H1, need separate validation. There is no compatibility claim for Windows 10, x86, ARM64 or emulation.

The account test target is the signed x64 Codex CLI 0.180.0 with the built-in OpenAI provider. Existing ChatGPT sessions and browser sign-in both need verification before stable support. A signed-out check cannot verify quotas. The widget and local history can run without the CLI.

1. In PowerShell, from the package folder, compare `(Get-FileHash .\win-prompt.exe -Algorithm SHA256).Hash` with the digest from a trusted source. A hash alone cannot identify the publisher. Stop on a mismatch or Windows trust warning.
2. Keep the executable, this guide, `LICENSE`, `THIRD-PARTY-NOTICES.txt` and `COPYRIGHT-library.html` together in a fresh private folder such as `%LOCALAPPDATA%\Programs\WinPrompt`. Launch `win-prompt.exe` normally.

**Missing VCRUNTIME140.dll?** Install or repair Microsoft's [latest supported Visual C++ v14 Redistributable for x64](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170), at least as recent as the app's build tools. For [Universal CRT](https://learn.microsoft.com/en-us/cpp/windows/universal-crt-deployment?view=msvc-170) or system component errors, use Windows Update. Ask IT if repair needs elevation. Never download individual DLLs or elevate WinPrompt.

## Choose what to connect

The two permissions are independent.

- **Enable local history…** counts tokens across all accounts in one existing local Codex home (`CODEX_HOME` or the default `%USERPROFILE%\.codex`). It reads `sessions` and `archived_sessions` and estimates costs using embedded prices. No CLI or sign-in is required. Review a changed folder before resuming.
- **Connect to Codex…** requires a separate [Codex installation](https://developers.openai.com/codex/cli/). WinPrompt looks only at `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe`, checks the OpenAI signature and ignores PATH and shell wrappers. It probes stable 0.x versions from 0.180.0. Quotas require a compatible CLI, the same home, the built-in OpenAI provider and ChatGPT sign-in. API keys provide no subscription quotas. If unavailable, repair or update the official installation and choose **Retry**.
- **Disconnect from Codex** drops account permission and in-memory replies. Codex stays signed in and local history keeps its own setting.

## Update, move or remove

Keep `%LOCALAPPDATA%\WinPrompt` private. It holds `settings.json` with saved permissions, `instance.lock` and, with history enabled, `index.key` and `usage.sqlite3`. The unencrypted index stores up to 35 days of counts, dates, models and coded identifiers. It excludes prompts and responses.

**Update or roll back.** Choose **Exit WinPrompt** in the tray. Keep the previous verified package. Replace the whole package at the same path and restart. Startup and private files stay in place. Prices can change. If an older build rejects newer settings or an index, return to the compatible build without resetting or clearing data. The protected key depends on the original file and directory identities. A profile copy may be unusable.

**Updating to 1.1.1 from 1.0.0 or 1.1.0.** Your settings, permissions and history index carry over without a rebuild. Compact shows limits by default. Right-click the widget or tray icon and check **Show API in Compact** to restore the estimate. The full card and hover tooltip still include local usage when available.

**Before returning to 1.1.0**, uncheck **Show API in Compact**. For 1.0.0 also set **Transparency → System**, **Widget scale → 100%** and **Animations → System**. Wait for the settings to save and resolve any warning before exiting. If an older version cannot read your settings, it leaves the file intact with both data sources off. Reopen 1.1.1 to restore the compatible settings. Do not reset the file.

**Before upgrading from 0.3.1**, check that the original session files you need are still available. Your settings and permissions carry over. If history uses a decoder 2 index, versions 1.0.0 through 1.1.1 show **History unavailable** and set the old index aside when possible. The isolated copy still expires under the 35-day retention policy.

Choose **Rebuild index…** and check the folder. **Clear and rebuild index** replaces the old index and key. Only available records within the retention window can be counted again. Totals can fall because decoder 3 rejects malformed records that older builds could count.

**Returning to 0.3.1 after a rebuild.** A decoder 2 build cannot read the new index. Return to the compatible build to resume. If you must count on the older build, first restore the settings compatible with 1.0.0 as described above. In the current version choose **Disable and clear local history…**, confirm **Disable and clear** and wait for cleanup. Then roll back and enable history again. The old counting error can return.

**Before moving or uninstalling**, turn off **Start with Windows** in the old copy and verify it is off. A new path cannot take over the old command. If already moved, restore the trusted copy at the original path to disable startup. For a Windows-disabled, blocked, occupied or unreadable entry use **Recheck startup**. A stale entry can remain. Leave it and Windows policy alone.

**To erase history**, choose **Disable and clear local history…** or **Clear saved history data…** before exiting. Wait for removal of the index, sidecars, quarantined copy and key. Use **Retry cleanup** or **Retry saving settings** on failure. Only records still in Codex can be rebuilt.

**Move or uninstall.** Choose **Exit WinPrompt**, then move or remove only the app package. After moving, opt into startup again if desired and allowed. Reinstalling can resume saved permissions. To forget them too, complete history cleanup first, then remove the remaining WinPrompt settings and lock file after exit. Leave unfamiliar files, Codex data, credentials and shared runtimes untouched.

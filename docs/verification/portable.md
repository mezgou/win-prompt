# Rehearse a portable update on Windows 11

Use this [local check](https://github.com/mezgou/win-prompt/issues/11) on an unlocked x64 desktop with Explorer. Record the OS build and edition, x64 runtime version, signed CLI version or absence, UTC date and exact source revisions. Keep the results in the PR. A development host cannot establish clean-install support.

## Exercise the staged files

[Stage](../STAGING.md) the two trusted revisions separately. Keep both checksum lists outside the packages. Record the EXE hashes even when version strings match. For a control predating the staging guide, use the current guide and notice collector only after checking its dependency graph and licenses.

Confirm that both revisions support isolated `--sample` mode before running either. Use a fresh private directory with spaces outside Cargo output. Copy the five old files there. In PowerShell 7 from the checkout, set `$Package` to that absolute directory and `$Sums` to the corresponding trusted `SHA256SUMS` path. Stop on any mismatch or trust warning.

```powershell
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
function Test-WinPromptPackage([string]$Folder, [string]$Sums) {
    $expected = 'win-prompt.exe', 'LICENSE', 'DISTRIBUTION.md', 'COPYRIGHT-library.html', 'THIRD-PARTY-NOTICES.txt'
    $files = Get-ChildItem -LiteralPath $Folder -Force | Sort-Object Name
    if (Compare-Object $expected $files.Name -CaseSensitive) { throw 'Unexpected package contents.' }
    $actual = foreach ($file in $files) {
        if ($file.PSIsContainer -or $file.LinkType) { throw 'Expected regular files.' }
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
        "$hash  $($file.Name)"
    }
    if (Compare-Object (Get-Content -LiteralPath $Sums) $actual -CaseSensitive) { throw 'Digest mismatch.' }
    (Get-Item -LiteralPath "$Folder\win-prompt.exe").VersionInfo |
        Format-List FileVersion, ProductVersion, FileVersionRaw, ProductVersionRaw
}

Test-WinPromptPackage $Package $Sums
$env:WINPROMPT_TEST_PACKAGE = $Package
cargo test --locked --test lifecycle -- --ignored --exact staged_package_tray_lifecycle --nocapture --test-threads=1
Test-WinPromptPackage $Package $Sums
```

1. Require one passing [lifecycle test](../../tests/lifecycle.rs). Compare both file and product versions with the staging record before and after each run. The test starts the specified EXE with `--sample` in its own folder. It checks passive launch, the Explorer icon, Compact and Expanded hit testing, process exit and icon removal.
2. After exit, set the old folder aside. Put the proposed package at the same path, change `$Sums` and repeat. Restore the old package and its checksum list for rollback. Move the proposed package to a second path with spaces and Unicode, update both variables and test there.
3. After exit remove only the verified package copies. Check that the independent synthetic profile and source hashes below are unchanged. The [sample](../../src/runtime.rs) opens no user directory or workers. Never launch normally against the developer profile. Changing `LOCALAPPDATA` alone does not redirect the Windows known folder.

## Check state independently

Run the [Rust baseline](../CHECKS.md#rust-baseline) once. Include the following evidence separately from the package runs.

- **Startup.** The three [transaction tests](../../src/platform/startup.rs) create and verify removal of unique `HKCU\Software\WinPromptFixture-*` keys. Compare the exact quoted command before and after approved changes, an external replacement and a move. The new path must treat the old command as foreign. Approval markers are simulated. Check that the disabled command survives recheck and retry. Leave real Run values, Startup Apps and policy alone.
- **CLI and settings.** The [missing CLI case](../../src/runtime/ui/recovery/tests.rs) injects a failed inspection. Require explicit Retry. On a host with a trusted CLI run the following [signed-out check](../../tests/support/account_active.rs) and [private desktop check](../../tests/support/settings.rs). Require two signed-out reads, no surviving child and explicit confirmation before accepting replacement settings. Without the CLI run the settings case alone.

```powershell
cargo test --release --locked --lib -- runtime::sync::tests::active::signed_out_smoke runtime::ui::settings::settings_review_round_trip --ignored --exact --nocapture --test-threads=1
```

### Upgrade and rollback with synthetic history

Use [worker fixtures](../../src/runtime/workers/tests.rs) in disposable copies of each revision. Build each test executable separately with `cargo test --locked --lib --no-run`. Use a fresh process for each stage and the same Windows user and private directory throughout one sequence. Keep stage-specific probes in the test module. Use `Instance::at` and `local_worker` with a generated home. Never copy a protected key between directories.

1. Save a nondefault anchor, quiet mode and **7 days**. Require both grants off and no key or index. Grant history only on an empty home and stop the worker. Generate 700 distinct responses using `record_at` with one recent UTC timestamp. Use `sessions/rollout-2026-12-27T01-00-00-11111111-0000-7000-a000-123456789abc.jsonl` to match the [fixture](../../tests/fixtures/rollout-0.180.0.jsonl) thread.
2. Open `History` with the existing key. Between `History::step` calls, verify a plain source with `state='reading'` and `0 < committed < byte_length`. Stop there. Reopen with a compatible revision. Require one complete cursor at EOF, 700 facts, 10,220,000 tokens, $32.41 and no gaps. Check SQLite integrity and foreign keys after closing the worker. Compare source, key and settings hashes. Roll back, then interrupt the reverse direction in a fresh root.
3. Lock `index.key` against sharing and confirm removal. Require history off, durable pending cleanup and no further scan. Exit, release the lock and reopen with a worker that rejects any home lookup. Require removal of the key, database, quarantine and sidecars. Preserve preferences and sources. To forget the remaining settings, follow the [explicit removal steps](../DISTRIBUTION.md#update-move-or-remove).
4. In a separate root follow the [decoder change](history-upgrade.md#decoder-2-to-3). Compare settings, key, database and source hashes across the refused downgrade. Use the [bounded SQLite failure cases](../../src/runtime/workers/tests/restart.rs) for full and interrupted commits. Never fill a host volume.

Report normal first launch, absent runtime, actual Windows logon and approval, physical storage exhaustion and authenticated accounts as untested unless independently observed. Keep the [release checklist](../ROADMAP.md#stable-release-checklist) separate.

# First changed frame during history import

Run [the opt-in probe](../../tests/support/first_frame.rs) on a dedicated, unlocked Windows 11 x64 console with Explorer. It measures **posted Tab to the first displayed change of focus** in Expanded. It includes the native message queue and the widget's real UI, history worker and Windows compositor. Hardware keyboard latency, panel scanout and pixel response are outside this interval.

## Before the run

- Confirm permission to observe the test display. Use only a private lab with no personal content or notifications. Keep the pointer off the top-right widget and leave the keyboard, focus and display settings alone.
- Use an unrotated, extended or single primary display at 100% DPI, default text size, normal contrast and fixed refresh. Record the Windows build, graphics driver version, display mode, power plan, Rust toolchain, revision and build flags. Keep hardware identifiers private.
- Use a private build directory and the [pinned toolchain](../architecture/08-rust.md). The fixture creates a temporary history and index. No account, installed CLI, startup changes, global input hooks or installed application profile are needed.
- The observer uses [DXGI desktop duplication](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api) on the primary output. Windows supplies an output texture. Only two six-pixel strips inside the test header are transferred to the CPU. The observer retains timing and classification data only. It runs without elevation and saves no images or ETL files.

## Run

```powershell
cargo build --release --locked
if ($LASTEXITCODE) { throw 'Release build failed' }
```

Use a PowerShell session with the default host target. Record the SHA-256 of the production EXE before and after the probes. Use the same target directory throughout. For a final candidate also follow the [image verification procedure](../architecture/07-verification.md#targeted-commands).

```powershell
$target = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$exe = Join-Path $target 'release\win-prompt.exe'
$before = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
cargo test --release --locked --lib runtime::response::loaded_tray -- --ignored --exact --nocapture --test-threads=1
if ($LASTEXITCODE) { throw 'Tray control failed' }

$previous = $env:WINPROMPT_FRAME_LAB
try {
    $env:WINPROMPT_FRAME_LAB = 'private'
    cargo test --release --locked --lib runtime::ui::first_frame::during_import -- --ignored --exact --nocapture --test-threads=1
    if ($LASTEXITCODE) { throw 'Frame lab failed' }
} finally {
    $env:WINPROMPT_FRAME_LAB = $previous
    if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $before) {
        throw 'Production image changed'
    }
}
```

Check that each command ran exactly one ignored test. The tray control measures message round trips and worker delivery. Keep those results separate from display latency. After exit check that the temporary widget, background, icon and test process are gone. Use `wpr -status` before and after if WPR is installed. Never cancel someone else's recording.

## What counts as a sample

1. Use a fresh disposable index and 80,000 distinct responses derived from the [rollout fixture](../../tests/fixtures/rollout-0.180.0.jsonl). Record the input bytes. Require increasing nonzero partial totals during the loaded series, further progress with indexing still active after the last input, then exactly 1,168,000,000 tokens with no gaps. Repeat the input series on that completed index.
2. On each pass, return to **Account** with a keyboard tray activation (`NIN_KEYSELECT`) so its outline is visible. Post one `WM_KEYDOWN(VK_TAB)` to the owned widget. Take QPC immediately before posting, at UI dispatch and on return from drawing the **Collapse** focus outline. Keep only the first matching desktop update. Both strips must switch from the old to the new signature. Ignore pointer-only updates and unrelated frames with unchanged focus. Discard a trial if the header moves or is covered.
3. [DXGI frame information](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_2/ns-dxgi1_2-dxgi_outdupl_frame_info) identifies the changed pixels and desktop update time. It does not give a display time or a shared compositor ID. On the [Windows compositor clock](https://learn.microsoft.com/en-us/windows/win32/directcomp/compositor-clock/compositor-clock), inspect every frame ID from the last completed frame before posting (exclusive) to the last created frame at acquisition (inclusive). Match the active primary display path by adapter, source and target. Require **one** nonzero target present after the later of input and the last unchanged desktop update, up to the changed update. Only then apply the 1 ms maximum present-to-update skew. The 1 ms bound is an empirical rejection rule for this lab. Windows supplies no skew guarantee.
4. Require ordered times from input through dispatch, drawing, composition start, present, desktop update and [target completion](https://learn.microsoft.com/en-us/windows/win32/comp_swapchain/comp-swapchain-examples). Use `completedStats.time` with matching nonzero present counts. The observer spaces the inputs by three compositor ticks and varies the Tab offset over 20 phases of the refresh interval. Windows can publish completion statistics on the next composition. Validate retrospectively that **both** the Account reset and the Tab result were displayed before the following input.
5. The Left key on Account must dispatch without changing either outline for 125 ms. Check that unrelated desktop updates occur with the moving background. A separate Tab held at dispatch for 75 ms must include the delay. Exclude controls and warm-up from the normal distributions. Missing controls, missing display evidence or an interrupted run leave the result open.

## Reporting

Use a fixed synthetic background, then a moving stripe behind the widget. Each gets one warm-up and five measured runs. Do not flush system caches. The output groups rejections by the failing input (`Open` for the reset, `Tab` for the measured change) and the first reason below. Include rejected control counts separately. Never replace a missed first update with a later match.

| Rejection | Evidence missing |
| --- | --- |
| `Accumulated`, `Ambiguous` | DXGI combined updates or the strips did not show one intact focus state. |
| `Ordering` | Timestamps went backwards or composition began before drawing returned. |
| `Statistics` | Frame history was unavailable, incomplete or exceeded the bounded search. |
| `NoPresent`, `Competing`, `Skew` | No single target present in the interval met the skew bound. |
| `Incomplete`, `Late` | The same present was not confirmed at or after the desktop update and before the next input. |

For each workload and background report valid events, drops by reason, median, nearest-rank p95 and worst input-to-display time. Keep the median and maximum of run p95s. Each reported run needs at least 100 valid events out of 140 attempts. Investigate any reproducible p95 at or above 50 ms before claiming the target. An exhausted fixture invalidates the run. Record the gap and qualify any larger workload separately. Keep recording intervals short.

This release-profile test uses test-only observers and an isolated worker. It does not launch the production image against a real profile. Repeat the controls and measurements on the final candidate tree. [Stable acceptance](../ROADMAP.md#stable-release-checklist) still requires evidence for the actual shipping image in an approved environment.

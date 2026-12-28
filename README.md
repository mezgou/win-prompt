<p align="center">
  <img src="./resources/brand/winprompt/WinPrompt.png" width="96" height="96" alt="WinPrompt logo" />
</p>

<h1 align="center">WinPrompt</h1>

<p align="center">
  <code>v0.0.0</code> · Native development preview
</p>

<p align="center">
  <strong>A lightweight, native Windows 11 widget for Codex</strong><br />
  Check your remaining quota and reset times at a glance<br />
  Track token usage on this PC and see what it would cost at API rates
</p>

## Using WinPrompt

WinPrompt runs in the Windows notification area. In **Hybrid** mode the compact
widget stays above ordinary windows and expands on the desktop. Select the tray
icon to open it. Press **Esc** to go back or collapse it. Right-click the icon
for **Tray only**, **Quiet mode**, position controls and **Exit WinPrompt**.

The current validation target is **Windows 11 x64**. Development checks have run
on build 26300. The compatibility and performance reviews for 1.0 are still open.

### Build and try it

Install Rust through rustup and the Visual Studio C++ build tools with a Windows
SDK. The repository pins Rust 1.101.0 for the x64 MSVC target. In PowerShell, run

```powershell
cargo build --release --locked
.\target\release\win-prompt.exe --sample
```

The sample shows fabricated values and leaves your WinPrompt data alone.
Exit from its tray menu. Start the same executable without `--sample` to use
the widget. Account access, history indexing and Windows startup are opt-in.

### Choose data sources independently

- **Connect to Codex…** checks limits through the installed Codex CLI. Review
  the folder before connecting. The current integration targets the signed
  Windows installation of Codex CLI 0.180.0 under
  `%LOCALAPPDATA%\Programs\OpenAI\Codex`. A ChatGPT sign-in updates the
  session shared with other clients using that folder. **Disconnect from Codex**
  stops WinPrompt's access and leaves the CLI signed in.
- **Enable local history…** reads usage records on this PC. Choose **Today**,
  **7 days** or **This month** in local calendar time. API equivalent estimates
  use a [bundled price catalog](resources/pricing/README.md). They exclude
  tool charges, discounts and subscription credits. An incomplete subtotal is
  marked partial. A dash means there is no usable figure.

### Storage and removal

Settings and the optional 35-day usage index live in `%LOCALAPPDATA%\WinPrompt`.
The SQLite database stores activity times, recognized models, counters and
keyed identifiers. It is **unencrypted**. Windows protects the separate index
key using DPAPI. Account limits stay in memory.

Choose **Disable and clear local history…** to remove WinPrompt's index and
key while keeping the original Codex files. Before removing the executable,
turn off **Start with Windows** if enabled, then exit from the tray. To remove
saved preferences as well, delete the WinPrompt data folder after exit.

### Verify a build

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
.\tools\Check-Version.ps1
```

The last command checks the README and the release executable against
`Cargo.toml`. When preparing a new version, update the package version and
lockfile first, then run `.\tools\Check-Version.ps1 -UpdateReadme`.

The default tests use synthetic inputs. On a dedicated interactive desktop
with Explorer running, check launch, focus, window shape and rapid exits with

```powershell
cargo test --release --locked --test lifecycle -- --ignored --nocapture
cargo test --release --locked --test performance sample_exit_after_resize -- --ignored
```

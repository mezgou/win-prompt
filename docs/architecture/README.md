# WinPrompt architecture

WinPrompt is a Windows 11 companion for Codex. It should answer two independent questions at a glance. How much allowance does the active account have left? How many tokens did Codex use on this PC, and what would those tokens cost at API rates?

The native beta implements these boundaries. The [release checkpoint](../PROGRESS.md) links to the current work. Use the [verification reference](07-verification.md) for measurements. Use the [design specification](../design/README.md) for styling and interaction.

## System boundary

One Rust executable runs in the interactive user's session. It owns a tray icon, a single visible widget surface and a local cache. Windows supplies window management and composition. The installed Codex CLI supplies its own authentication and connection to OpenAI. WinPrompt has no web runtime, hosted backend, listening port or Windows service.

```mermaid
flowchart LR
    User["User and Windows events"] --> Shell
    subgraph Process["WinPrompt"]
        Shell["Win32 shell"] -->|events| Core["Application state"]
        Core -->|presentation| Shell
        Core -->|view model| Paint["Windows Composition and Direct2D"]
        Core -->|refresh or sign in| Sync["Codex worker"]
        Sync -->|account observations| Core
        Core -->|index or query| Index["Local worker"]
        Index -->|usage and settings| Core
        Index --- Cache[("Local SQLite index")]
    end
    Sync <-->|private stdio| CLI["Installed Codex app-server"]
    CLI <-->|authenticated requests| Service["OpenAI"]
    Logs["Local Codex usage records"] -->|read only| Index
    Prices["Bundled rate table"] --> Index
    Paint -->|visual tree| Window["Widget HWND"]
    Shell -->|placement and input| Window
```

The UI thread makes small, deterministic decisions. Two independent workers handle slow operations. A blocked login must never freeze dragging, delay a tray command or stop the local counter. A long history scan must never block quota refresh.

## One interaction, three independent paths

While an editor is active, the widget stays compact. Returning to a recognized desktop changes only the presentation. Opening the widget explicitly lets it take focus. An editor switch never triggers history parsing on the UI thread.

| Change | Work needed | What stays unchanged |
| --- | --- | --- |
| The active window changes | Recompute presentation and placement from the latest OS observation. | Account identity, quotas and token counts. |
| A quota reaches its reset time | Mark it pending and schedule one read if visible. | All local usage evidence. |
| Codex appends a response | Validate one record, deduplicate it and update affected local periods. | The reported percentage until the service confirms a change. |
| The selected period changes | Project one of the prepared local summaries. | Current allowances, active connection and source cursors. |
| The saved settings file changes outside WinPrompt | Stop both sources, retire pending decisions and offer [review](06-storage.md#external-settings-changes). | The replacement file, Codex data and Windows startup registration. |

## Rules that hold across modules

1. **The service owns limits.** Show the windows, balances and timestamps it reports. A plan name is a label. A passing deadline requests a refresh and proves nothing about the next allowance.
2. **Count and price the same work.** Period totals come from observed local Codex usage. The optional account summary has a different scope. Keep it separate. Missing evidence is distinct from zero.
3. **One state owner.** Events enter a reducer. It decides what to show and which effects to request. Workers return observations. Rendering and persistence never decide policy.
4. **Pay for changes.** Wait for events and actual deadlines. Keep a stable visual tree, update changed values and process only new history during normal operation.
5. **Leave Codex in control.** The widget does not handle passwords or read credentials. Local usage indexing is optional. Persist only the minimum counters and metadata needed to resume it.
6. **Fail independently.** An expired login, missing price, corrupt index or unavailable GPU each degrades its own feature. The tray must remain usable.

## Reading order

| Question | Decision record |
| --- | --- |
| Where does new code go? | [01 · Codebase and dependencies](01-codebase.md) |
| Who owns state, time and background work? | [02 · Runtime and lifecycle](02-runtime.md) |
| How does hybrid mode work on Windows? | [03 · Window and composition](03-windows.md) |
| How do we read an account without handling credentials? | [04 · Codex integration](04-codex.md) |
| How do records become token totals and dollar estimates? | [05 · Usage and pricing](05-usage.md) |
| What survives a restart and how is it protected? | [06 · Storage and privacy](06-storage.md) |
| What must be proven before shipping? | [07 · Verification and performance](07-verification.md) |
| Which Rust features are useful here? | [08 · Rust toolchain and conventions](08-rust.md) |

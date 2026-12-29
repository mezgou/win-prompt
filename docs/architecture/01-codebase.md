# Codebase and dependencies

Start with one Cargo package, `win-prompt`. Build `win-prompt.exe` from a small binary target and keep the implementation in the package's library target `win_prompt`. Expose one entry point, `run`. Use private modules and `pub(crate)` for internal interfaces. This keeps unit tests near the decisions they exercise and avoids publishing an API between crates before its shape is understood.

## Module ownership

This tree groups the main files in the native beta. Each `name.rs` declares its children in `name/`. Create a file when its first behavior lands.

```text
Cargo.toml                 package, dependencies, lints and profiles
Cargo.lock                 reviewed application dependency graph
rust-toolchain.toml        reproducible stable toolchain
build.rs                   embed the Windows manifest and resources
resources/
  windows/                 application manifest and Windows resources
  brand/                   logo and application artwork
  pricing/                 dated API rate tables and source metadata
src/
  main.rs                  Windows subsystem, top-level failure handling
  lib.rs                   run(), composition root
  domain.rs
  domain/
    account.rs             auth kinds, limit windows, balances, status
    usage.rs               counters, evidence, coverage and scope
    period.rs              local calendar intervals from supplied time zone
    pricing.rs             rate lookup, checked arithmetic and aggregation
  app.rs                   AppState, events, commands and reducer
  app/
    connection.rs          account consent, identity, selection and observations
    history.rs             history consent, cleanup, calendar and generations
    preferences.rs         tentative edits, acknowledgements and reload decisions
    schedule.rs            freshness, deadlines, retry and coalescing
    presentation.rs        visibility, activation, size and stacking policy
    view.rs                English formatting and accessibility values
  runtime.rs
  runtime/
    ui.rs                  owner-thread dispatch, UI Automation and recovery
    mailbox.rs             bounded commands and completion wakeups
    workers.rs             local and Codex worker lifetime and dispatch
    workers/history.rs     watches, scan steps, preferences and index maintenance
    workers/preferences.rs file revisions and durable account permission
    sources.rs             verify Codex installation and source identity at use
    local.rs               cooperative history work, cleanup and cancellation
    sync.rs                Codex transport and request lifetime
  platform.rs
  platform/
    window.rs              hidden host, widget HWND and message translation
    shell.rs               tray and native menu
    desktop.rs             foreground, desktop and fullscreen observations
    session.rs             lock and session changes
    startup.rs             per-user Windows startup registration
    placement.rs           monitor geometry, DPI and input regions
    accessibility.rs       UI Automation bridge
    watch.rs               settings and history directory notifications
    signal.rs              bounded waits and wakeups
    history.rs             scoped Codex directory access
    process.rs             child job, handles and browser handoff
    local.rs               app data paths, file identity, key protection
    local/settings.rs      validated settings reads and checked replacement
  render.rs
  render/
    device.rs              compositor, D3D11 and Direct2D device lifetime
    scene.rs               draw the scene and its imagery
    motion.rs              transitions and frame scheduling
    backdrop.rs            backdrop effects and fallback
    layout.rs              shared geometry for drawing, hit tests and UIA
    text.rs                DirectWrite measurements and bounded layout cache
  codex.rs
  codex/
    session.rs             handshake and refresh orchestration
    login.rs               sign-in flow and browser destination checks
    transport.rs           bounded stdio frames, request IDs and deadlines
    wire.rs                versioned Serde types for allowed methods
    normalize.rs           observed facts and protocol compatibility
  usage.rs
  usage/
    discover.rs            root policy, source inventory and cursor checks
    reader.rs              bounded JSONL and compressed streams
    normalize.rs           usage records, identity and duplicate evidence
    catalog.rs             parse and validate bundled prices
  storage.rs
  storage/
    settings.rs            preferences, schema validation and serialization
    index.rs               SQLite transactions, cursors and range queries
    index/version.rs       SQLite schema and compatibility checks
tests/
  fixtures/                synthetic rollout shared by history tests
  support/                 fake CLI, disposable profiles, native harnesses and measurements
  lifecycle.rs             executable-level acceptance tests
  performance.rs           counter checks and opt-in release executable measurements
  version.rs               README and Cargo version consistency
docs/architecture/         decisions and verification gates
```

## Allowed dependencies

The runtime wires together concrete components. The same arrows describe allowed Rust imports, with tests allowed to supply fakes at the boundary.

```mermaid
flowchart TD
    Boot["lib / runtime"] --> App["app"]
    Boot --> Platform["platform"]
    Boot --> Renderer["render"]
    Boot --> Codex["codex"]
    Boot --> Usage["usage"]
    Boot --> Store["storage"]
    Renderer --> App
    Platform --> App
    Codex --> Domain["domain"]
    Usage --> Domain
    Store --> Domain
    Store --> App
    App --> Domain
```

- `domain` has no filesystem, network, OS handles or implicit clock. Give it values. A pricing test runs with an in-memory table and an explicit timestamp.
- `app` consumes facts, emits commands and computes presentation. The reducer never launches work. Give external observations types such as `Desktop` and `AccountSnapshot`. Keep JSON, SQLite rows and raw Windows messages in their adapters.
- `platform` and `render` share geometry *through the runtime*. The renderer returns a layout with semantic targets and bounds. The runtime projects it into input and accessibility descriptions for the shell. Neither subsystem calls back into the other.
- `runtime/sync.rs` passes an owned pipe transport and browser handoff capability to `codex`. `runtime/local.rs` passes validated file handles and checkpoints to `usage`, then commits the returned facts through `storage`. Adapters never reach into another adapter's state. Use value types or a narrow callback for each seam.
- `storage` maps settings to application preferences and usage rows to domain values. SQL and serialized fields are private. Migrations never construct a window or start Codex.

Keep controller code out of `main.rs`. The shell reports intent, such as a selected period, rather than calculating new totals. A changed CLI field belongs in `codex/wire.rs` and a fixture. A new allowance duration normally needs no code. A new price is a catalog change unless its billing rule is new.

## Dependency budget

| Component | Initial choice | Reason |
| --- | --- | --- |
| Windows integration | `windows` from [Microsoft windows-rs](https://github.com/microsoft/windows-rs) | Generate bindings for the required Win32, WinRT and graphics APIs. |
| Scheduling | Standard threads, bounded channels and Win32 notifications | Two independent blocking workloads and a native message pump. |
| Protocol and settings | `serde`, `serde_json`, `semver` and `url` | Check the CLI version, decode expected fields and validate the browser handoff with a URL parser. |
| Civil time | [`jiff`](https://docs.rs/jiff/latest/jiff/tz/struct.TimeZone.html) with Windows zone data | Compute local day boundaries across offset changes. |
| Local index | `rusqlite` with bundled SQLite | Single owner, transactional replay, no database service. |
| Archive and identity | `zstd` streaming decoder and `blake3` keyed hashing | Read supported archives and avoid persisting raw identifiers. |

Keep Win32 features explicit. Review transitive features and native build requirements, including SQLite and Zstandard. Bundle the catalog at build time. No HTTP client, async executor, web renderer, plugin framework or general event bus is needed for these paths. Reconsider package boundaries only when a component has a separate consumer or needs compiler-enforced isolation.

See [runtime](02-runtime.md) for executable boundaries and [Rust conventions](08-rust.md) for toolchain, profiles and unsafe code.

---

[Architecture overview](README.md) · [Next · Runtime](02-runtime.md)

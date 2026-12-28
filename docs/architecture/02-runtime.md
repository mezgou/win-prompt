# Runtime and lifecycle

One UI thread owns `AppState`. Its only state transition is `update(state, event, now) -> effects`. Pass the current wall time, monotonic time and resolved time zone into the transition. Derive `Presentation` and `ViewModel` after it returns. Apply effects outside the reducer so a synchronous Win32 callback cannot borrow state twice.

## State and effect contract

`AppState` holds preferences, the latest desktop observations, temporary interaction, a calendar revision, separate account and local generations, source observations and pending work. A source may be disabled, loading, ready, stale or unavailable. Coverage is an independent property. A freshly computed subtotal can still be partial. Keep observation time separate from the most recent attempt.

| Event | Decision | Effect or output |
| --- | --- | --- |
| `DesktopChanged` | Apply presentation priority to the latest observation. | Update window placement and graphics only if different. |
| `ConnectRequested` | Record permission for the chosen CLI and home. | Persist settings, then request the first account read. |
| `RefreshDue` | Check visibility, permission, backoff and the in-flight request. | Start one read or set a pending flag. |
| `AccountObserved` | Validate identity and generation. Normalize freshness per field. | Recompute account values and reset deadlines. |
| `HistoryEnabled` | Bind consent to the resolved root. | Persist consent before starting discovery. |
| `UsageObserved` | Validate generation and calendar revision. | Replace the affected summaries and report coverage. |
| `PeriodSelected` | Select a prepared summary. | Persist the preference and update its projection. |
| `ExitRequested` | Reject new commands. | Cancel work and start ordered teardown. |

## From launch to first useful values

```mermaid
sequenceDiagram
    participant UI as UI thread
    participant Local as Local worker
    participant Sync as Codex worker
    participant CLI as Installed CLI
    UI->>UI: Acquire instance lock and register tray
    UI->>Local: Load preferences
    Local-->>UI: Settings or safe defaults
    UI->>UI: Resolve visibility and present known state
    par Account path if connected and visible
        UI->>Sync: Refresh with generation and request ID
        Sync->>CLI: Start app-server and read account
        CLI-->>Sync: Account and quota observations
        Sync->>CLI: Close and reap
        Sync-->>UI: Result or classified failure
    and Local path if enabled
        UI->>Local: Query retained facts and reconcile sources
        Local-->>UI: Cached totals with coverage
        Local->>Local: Commit new facts and checkpoints
        Local-->>UI: Updated period summaries
    end
    UI->>UI: Recompute changed output and next deadline
```

The local settings read precedes data access. First run defaults to hybrid placement, no autostart, no history access and no active Codex connection. A single explicit connect action allows subsequent use of the installed session. A second, independent choice enables local history. A settings error leaves both off. No login page opens on launch. See [Codex](04-codex.md) and [storage](06-storage.md).

Acquire a nonblocking exclusive file lock in the user data directory before starting workers. A second launch may send a payload-free show request to the existing host in the same interactive session and exit. It must never take over a live lock or write the database. If the directory is inaccessible, fail explicitly instead of creating another instance in a different location.

## Ownership and message delivery

| Owner | Owns | Forbidden on that path |
| --- | --- | --- |
| UI thread, single-threaded apartment | Message pump, dispatcher queue, shell, state, renderer, deadlines | Waiting on a child, reading history, SQL, joining live workers in callbacks |
| Local worker | Settings, watch handles, one SQLite connection, parser, pricing and period cache | Account RPC and Windows UI objects |
| Codex worker | One active child at most, its request table, cancellation and pipe helpers | History, database and synchronous UI calls |

These are ownership boundaries. The Codex worker can sleep without a child. Temporary readers only live for a running transport. No polling pool is required.

1. Translate user actions, OS notifications and worker results into small typed events. WndProc callbacks record intent and return promptly. Defer effects that may trigger another callback until the current transition finishes.
2. Use a bounded command mailbox per worker. The UI never waits for space. Keep the latest desired query and preferences in state until accepted. Collapse repeated refreshes to one pending reason. Cancellation, disabling a source and shutdown have a separate wake signal and cannot be queued behind a scan.
3. Return bounded completions, retaining the newest replaceable progress snapshot per generation. Deliver terminal outcomes reliably, including failures. After enqueueing and releasing the queue lock, signal one auto-reset event for the sole UI waiter. Use [MsgWaitForMultipleObjectsEx](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-msgwaitformultipleobjectsex) with `MWMO_INPUTAVAILABLE`, the completion event and the nearest deadline. Drain a bounded batch, give input a turn and re-signal when work remains.
4. Send only owned data. Keep mutable handles on their owner thread. Never hold a mailbox lock while dispatching, calling the OS, drawing or running a query.

## Ordering and cancellation

Account and local state each have a separate monotonically increasing generation. Requests add a unique ID. Changing account binding, disconnecting, changing the source root, revoking consent or restarting a failed worker invalidates only the affected generation. Clear affected values immediately. Discard a result unless its generation and request ID still match. A detected account change replaces the entire account snapshot atomically. Do not mix new account metadata with old limits.

The local worker also owns the [settings revision](06-storage.md#external-settings-changes). Its generation accompanies queued operations and history plans. The UI can reserve an account query only for the published generation and exact saved binding. A short lock protects the binding and a weak reference to the current cancellation flag. No I/O runs under this lock. An ordinary save that keeps the same binding leaves an in-flight query alone.

On a settings conflict, advance that generation, signal account cancellation and close history and maintenance before reporting the change. Ignore requests still carrying the old generation. The reducer drops grants, provisional actions, observations and stale confirmations. Retain the current placement and visibility while the user decides. Keep the Windows startup observation independent of file contents. A local worker failure also turns off both sources and requires a restart.

On explicit **Reload settings…**, read a preview without access to Codex or the index. Only the subsequent confirmation can submit an apply operation. The worker samples the Windows startup state, checks the previewed revision again and returns the loaded preferences. Reloading never writes the startup entry. The application treats only acknowledged settings as durable.

The local worker returns all three period summaries with a source generation and calendar revision. A period switch normally selects an existing value. A changed date or zone invalidates the calendar revision and requests a new query. A stale result cannot relabel yesterday as today. Index progress and UI publication are separate, so a dropped progress event cannot drop a counted response.

## Refresh policy

Use one logical scheduler. These are starting values to tune against the [performance tests](07-verification.md). Bound retries across triggers, including repeated focus changes. Visibility means the effective state after applying [presentation rules](03-windows.md). A temporary tray preview is visible. An explicit refresh may bypass local delay but always honors a server retry deadline.

| Trigger | Action |
| --- | --- |
| Connected launch or reveal | If visible, read once when the snapshot is missing, older than two minutes or past a reset. |
| User refresh | Bypass age and local retry delay. Join an active request. Debounce rapid repeats for five seconds. |
| New local activity while visible | Coalesce events. Permit a refresh after a short quiet interval, at most once per two minutes. |
| Visible without other activity | Refresh after 15 minutes. This covers use on another computer and indexing being disabled. |
| Known reset reached | Flag the affected quota as awaiting confirmation. Request once per observed reset timestamp. A repeated past timestamp must not schedule an immediate loop. |
| Hidden, locked or suspended | Cancel background quota deadlines. Mark outstanding refresh needs dirty and service them on reveal. User-started login has its own lifecycle. |
| Transport or service failure | Retain stale values only for a confirmed unchanged account and workspace. Otherwise hide the previous observation. Retry while visible after 1, 2, 5 then 15 minutes with bounded jitter. Stop automatic retries on sign-in or compatibility failures. |

The countdown is computed from an absolute timestamp. Wake only when a visible label would change, normally once per minute. A countdown tick never causes a network read. On time change, resume or unlock, resample both clocks, time zone and visibility, expire outdated observations and schedule at most one catch-up per source. Recompute period boundaries at local midnight. Never replay missed timer ticks.

A directory notification is a hint. Batch bursts for about 250 ms with a two-second upper bound during ongoing writes. Suspend optional indexing while locked or asleep. Reconcile on return. The local worker gives control messages priority over the next bounded scan slice. A preference edit, manual query or shutdown must not wait for an entire archive.

## Termination and failure isolation

On exit, reject new work, hide the widget and invalidate both generations. Cancel native watches and pending CLI work, finish or roll back the current batch, persist accepted preferences and close the database. Continue pumping completions until workers finish. Close an unresponsive owned child after the bounded grace period. Release shell and graphics resources in [owner-thread order](03-windows.md), then release the instance lock.

During Windows session termination, acknowledge promptly. Rely on already committed transactions and recoverable settings. A worker failure becomes an unavailable source with an explicit retry path. A panicking graphics callback must never unwind into Windows. See [Rust boundaries](08-rust.md).

---

[Architecture overview](README.md) · [Next · Windows](03-windows.md)

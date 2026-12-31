# Storage and privacy

The local worker is the only writer. Windows owns the user profile. Codex owns its configuration, credentials and history. WinPrompt reads selected usage records in place and never writes to the Codex home. Account state is memory-only. After a restart the first quota observation comes from a new read.

## Data directory

Resolve the [LocalAppData known folder](https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid) for the interactive user. Use a private `WinPrompt` subdirectory with the user's profile permissions. Reject unexpected reparse points, shared destinations and untrusted writable locations. Never fall back to the installation directory or current project.

| File | Ownership and lifetime |
| --- | --- |
| `instance.lock` | Hold an exclusive open-file lock for the application lifetime. A leftover empty file has no authority. |
| `settings.json` | Versioned preferences, placement and opaque home and CLI bindings for independent permissions. Survives index rebuilds. |
| `index.key` | Random per-index key protected with user-scoped [DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata). Created only when indexing is enabled. |
| `usage.sqlite3` | Rebuildable local usage facts, cursor state and coverage. SQLite may create a temporary rollback journal alongside it. |

No prompt text, outputs, tool arguments, email addresses, account IDs, response IDs, request URLs, environment dumps, transcript paths or raw payloads go into the index or logs. Counters, timestamps and model keys still reveal activity. The database is **not encrypted**. Keyed identifiers reduce linkability and do not protect the user from other software running under the same Windows identity.

## Preferences and consent

Store a schema version and a validated allowlist of fields. Include hybrid or tray-only mode, quiet preference, selected period, position lock, monitor anchor and offsets, optional startup registration, Codex connection permission and local history consent. Persist user decisions only. Derive transient focus, visibility and loading state at runtime. Query actual startup registration at launch before reporting its state.

V1 through V5 are JSON objects. Require an object for the anchor, an object or null for a supplied account, a string for the period and fixed-length byte arrays for the opaque identities. Reject duplicate or unknown fields, positional structures and object-form periods. Preserve the optional pause field. A malformed or newer file starts with data sources off and stays untouched until explicit recovery.

Save [Animations and Transparency](../design/05-interaction.md#tray-and-context-menu) independently. Omit each field for **System**. Store **On** as `true` and **Off** as `false`. A new profile defaults to System for both. V1 through V3 always use System for transparency. Never store Windows settings, effect availability or the material shown during high contrast.

Write the oldest format that preserves the user's choices. Save placement, other preferences and independent permissions in the same checked replacement.

| Format | `animations` | `widget_scale` | `transparency` | `compact_api` |
| --- | --- | --- | --- | --- |
| V1 | Absent | Absent | Absent | Absent |
| V2 | Required boolean | Absent | Absent | Absent |
| V3 | Optional boolean | Optional integer | Absent | Absent |
| V4 | Optional boolean | Optional integer | Required boolean | Absent |
| V5 | Optional boolean | Optional integer | Optional boolean | Required `true` |

Only **Show API in Compact** uses V5. Hiding the estimate restores the oldest compatible format. This display choice never changes history access, pricing, the selected period or the account connection.

Save a nondefault [widget scale](../design/02-layout.md#widget-scale) as 80, 90, 110 or 120. An absent or unsupported integer percentage uses **100%** without rewriting the file on load. Reject an explicit null or wrong type for any override.

Older readers leave newer files intact with data sources off. Before rolling back to 1.1.0, uncheck **Show API in Compact** to restore V1–V4. Select **Transparency → System** for V1–V3. For V1 or V2 also select **Widget scale → 100%**. WinPrompt 1.0 requires V1, so also select **Animations → System**. Let the save finish and resolve any warning before exiting. If already on an older build, reopen a compatible build to do this. Resetting unreadable settings would discard those choices.

Coalesce movement until drag completion and submit consent changes immediately. Report failures. A failed reset cannot grant access or enable startup changes. Retry only the reviewed defaults, then persist subsequent edits separately. A temporary read failure offers a fresh review after access returns.

Bind history consent to the resolved local Codex home. Default to the selected CLI's supported home, or the user's standard local home when operating independently. Keep the scope identity opaque. Recheck the root before reading. A changed environment, moved home or conflicting CLI report pauses that source until confirmed. A different ChatGPT login in the same home does not change the device scope.

Disabling history invalidates its generation immediately. Stop watching, cancel scans, discard pending writes and remove the private index and key after closing the connection. Persist the disabled state before reporting completion. Report incomplete cleanup and retry at next launch. Clearing history here never deletes Codex files. Disconnecting the account separately cancels RPC and drops account state without signing out of Codex.

## External settings changes

The local worker starts one nonrecursive [directory notification](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesw) before reading, even if the file is absent. Share its completion event with the existing command and history wait. Check for completion on every wake and between work slices. Rearm before checking the file. Skip only recognized SQLite traffic. Ambiguous names, malformed notifications and overflow trigger a bounded recheck. Abandon permission if observation or verification fails.

For a private regular file up to 64 KiB, remember the volume, file ID and BLAKE3 digest of the bytes. Recognize an identical replacement by its new ID and a same-length edit by its digest. Track an oversized file using identity, length and change time without reading its contents. Keep only the stamp between operations. Missing settings are a distinct revision. Preserve checks for reparse points, multiple links, private permissions and the leased directory.

Flush a temporary file in the same directory. Check the original revision after preparing the [rename record](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info). Release the checked destination immediately before replacement. Never replace on first creation. Verify the resulting file before acknowledging a save. Retry a failed write only when the original revision can still be verified. Hold an existing checked settings file against edits and deletion during sensitive operations such as index removal.

WinPrompt has one writer under the instance lock. The rename publishes a complete file. It cannot atomically compare the previous identity and replace it. A different program under the same Windows identity could still race the final close and rename. File notifications are asynchronous. Detection takes effect when the worker handles the change, and an operation already in progress can finish. This protocol handles conflicting edits within the single-writer model. It does not isolate WinPrompt from malicious software in the same user session.

On conflict, [retire both sources](02-runtime.md#ordering-and-cancellation) and stop automatic writes. Preview only the saved permission states and any pending cleanup. Recheck the exact preview before applying it, even when two files have the same disclosure. A confirmed missing file loads defaults without creating a file. Confirmation of a valid replacement can resume saved permissions under the usual CLI and home checks. A pending removal requires the explicit **Reload and clear** choice during live review. Cancel leaves sources off for this session. A later launch follows the normal startup rule for valid saved decisions, including unfinished removal.

## Index contract

Use one `rusqlite` connection, foreign keys enabled, rollback journal mode `DELETE` and `synchronous = FULL`. A single owner needs no concurrent reader pool. Use parameterized statements and short transactions. Keep indexes narrow. Store all instants as UTC milliseconds, validate nonnegative counts against signed SQLite integer limits, and stream selected rows into checked Rust accumulators.

| Relation | Key | Values |
| --- | --- | --- |
| `meta` | singleton | Scope key, data format revision, decoder revision, last successful reconciliation. |
| `source` | `source_key` | Generation, format, length, modification stamp, committed offset or archive state, keyed boundary fingerprint and last seen time. |
| `fact` | `response_key` | Observation time, model key, six counters from [usage](05-usage.md), attribution and conflict flags. Index by observation time. |
| `gap` | Source, generation, reason and affected interval key | Reason code, count and optional UTC interval. Use a distinct key for an unknown interval. |

Use one index per active scope. Derive separate keyed digests for scope, source, checkpoint and response with distinct domain labels. A source identity includes volume and file ID from the opened handle. A response identity includes the scope and original response ID. If the key is unavailable, stop and rebuild under a new key after confirming the home. Never combine identities made with different keys.

### Revision and recovery checks

Before a consented open, pin the private files and inspect the active database read-only with SQLite's immutable option. Check the unsigned header revision even if only 64 bytes remain. An independent quarantine does not block a compatible live index. An orphaned quarantine or sidecar prevents fresh creation. A nonempty WAL with recognized magic can contain a committed revision invisible in the main file. Leave the set untouched and report it unavailable, including a standalone WAL. A compatible DELETE-mode rollback journal still goes through SQLite's ordinary recovery. Release the read pins before opening a writable connection under the single-owner lease.

Use the same unsigned interpretation of the header revision on the live connection. Require exactly one metadata row, with ID 1, the active keyed scope and the supported format and decoder, in the same transaction as the protected operation. On malformed metadata or before removal, inspect the two revision columns independently. A later row or the remaining column can identify a newer index. Bound each column probe to 256 rows plus one lookahead. A recognized higher version blocks use and removal. Preserve inconclusive oversized sets and unfamiliar non-null encodings. Missing columns, empty tables and nulls alone can still permit explicit cleanup of a damaged old index. Removal checks all selected databases and reopens the same files exclusively before deleting them.

### Atomic batch

1. Read a bounded slice outside SQL. Retain only normalized facts, gap summaries and the next safe checkpoint. Compare the source generation and previous cursor before committing.
2. In [one transaction](https://www.sqlite.org/atomiccommit.html), insert unseen responses. Ignore identical replays, flag timestamp ambiguities and quarantine conflicting facts. Update gap evidence and advance the source checkpoint together.
3. Commit before publishing. A crash before commit replays the batch. A crash after commit restores it by querying the index. A successful rescan replaces obsolete gaps for that generation only after reaching a valid end.
4. Maintain in-memory totals for the three periods from committed changes. Requery affected ranges after conflicts, changed attribution, catalog updates or calendar changes. Store neither floating-point costs nor pre-rounded totals.

Preserve accepted facts for 35 rolling days even if a source moves or disappears. This is a history of observed usage. Prune expired facts and dated gaps at startup and local day changes. Skip older facts during replay. Keep a compact checkpoint for each present source, prune missing-source metadata after the horizon and expire unresolved historical gaps conservatively. A forward jump of more than 48 hours from the trusted observation suspends pruning. Use the last trusted retention horizon for new records, leave the displayed result provisional and do not advance the durable reconciliation time. This also applies on reopening an index after a long absence.

Wait at least five monotonic seconds before accepting a new horizon. Compare the candidate wall time plus elapsed time with the current reading. An absolute difference of five seconds or more starts another hold. Consistent calendar, time zone and refresh notifications cannot shorten or restart the wait. Returning to the trusted range cancels it. Reconcile again after confirmation and drop the one-shot deadline once settled. A quarantine that reaches its age limit uses the same timing check and repeats file and version validation before removal. This guards against transient changes. A wrong system clock that advances steadily for the whole interval can still be accepted.

## Discovery and recovery

Open only regular rollout files below the approved local session directories. Check the final opened path, file identity and root containment. Reject redirected directories, device paths and network roots. Allow normal writer and rename sharing. Keep watch requests pending via overlapped [ReadDirectoryChangesW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesw). Queue changes before taking the initial inventory so appends during discovery are reconciled. A lost watch, zero-byte completion or overflow triggers a bounded inventory pass. If watching is unavailable, rescan on reveal, explicit refresh and resume, and surface reduced freshness.

Use `PRAGMA user_version` for ordered transactional migrations. Changing a decoder's counting semantics requires a clean rebuild. A catalog change only reprices retained facts. Never downgrade a newer database. On corruption, close and isolate the failed index, show uncertain coverage and offer a rebuild from available sources. Apply the same retention and cleanup policy to quarantined data. On disk-full errors roll back, preserve the last good cursor and stop automatic writes until recovery. Quota reads remain independent.

## Diagnostics

Keep a bounded in-memory ring of event codes, durations, counts and resource failures. Disable raw protocol tracing, SQL argument dumps and background uploads. Redact before formatting, including error chains and panic reports. Synthetic fixtures should contain recognizable sentinel strings that fail tests if written to any persistent artifact.

---

[Architecture overview](README.md) · [Next · Verification](07-verification.md)

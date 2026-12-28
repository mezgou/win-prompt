# Usage and pricing

The local counter answers how many tokens appear in the selected Codex history on this PC and what the same work would cost at published API rates. It runs offline, including while Codex is signed out. Enable indexing only by explicit opt-in for one trusted local `CODEX_HOME`. Include available history within the rolling 35-day UTC retention window.

The scope can include several accounts, workspaces and clients. A thread's [creator account](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/protocol.rs#L3640-L3654) can outlive a sign-in change. Never assign historical work to the current account. Cloud-only work, other machines and ephemeral sessions can be absent. Keep [account activity and quota](04-codex.md) separate even when the totals look similar.

## Read incrementally

The local worker runs `src/usage/` for discovery and decoding, `src/storage/` for checkpoints and facts, and pure `src/domain/` functions for periods, aggregation and prices. No parser runs on the UI thread.

1. Find canonical rollout files under [`sessions` and `archived_sessions`](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/rollout/src/lib.rs#L99-L100). Include [names with a separate rollout ID](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/rollout/src/rollout_file_name.rs#L41-L72). Prefer a plain `.jsonl` over its [`.jsonl.zst` sibling](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/rollout/src/compression.rs#L1298-L1304). A months-old session can receive new work. Directory dates only help prioritize discovery.
2. Coalesce filesystem notifications by `SourceKey`. Reconcile metadata on startup, resume and watcher overflow. Check file identity, length and checkpoint fingerprint before resuming. Replacement, truncation or a mismatch starts a new scan generation. A rename alone adds no usage.
3. Stream bounded chunks and yield between batches to serve queries and cancellation. Read only the fields needed below. Skip unrelated JSON values without constructing a conversation. Leave a final incomplete line pending. Drain an oversized line through its newline with bounded memory and record a gap.
4. Commit a `Batch` of sanitized facts, gaps and the next complete-line cursor in [one transaction](06-storage.md). A cancelled batch leaves the previous checkpoint intact.

For zstd, stream from the beginning with a capped decoder window and decoded byte budget per file. Keep decoder state across yields. On restart replay unfinished streams through deduplication. Never seek into compressed bytes using a JSONL offset. Mark completion only after clean end of stream. Corruption or a cap hit leaves partial coverage and suppresses retries until the source or policy changes. Tune the window, line and expansion limits against [synthetic fixtures](07-verification.md).

A temporary file read error is distinct from a zstd error. For an unchanged compressed source, look for the current generation's undated, unlinked `unreadable` marker on the existing `damaged` checkpoint. A simultaneous `archive` error takes precedence. Restart from byte zero on the next inventory, including manual refresh or restart. Reuse that generation and its response keys. A matching decoded offset cannot skip a replayed batch. Do not schedule a retry timer. At a clean end of the compressed stream remove only the temporary marker in the checkpoint transaction, even if a final JSONL line is still pending. An interrupted replay can finish in a later generation. Retire its older read markers in the paged gap query. Keep independent gaps and partial coverage. A permanent decoder failure still waits for a source or policy change.

### Keep backfill behind live work

Start with changed plain files and the newest activity. Walk remaining eligible history incrementally at lower priority. Prefer fresh append notifications between slices, but reserve periodic slices for older files so a long active session cannot starve the initial scan. Mark coverage pending until the inventory and queued changes converge. A source with a valid checkpoint and unchanged metadata costs a metadata check on reconciliation, with no full read.

Pause low-priority backfill on battery saver if it competes with interactive work. Keep the current counter usable and indicate incomplete coverage. On a scan of an active file, take a fixed end offset for that pass and enqueue later appends separately. This keeps a continuously growing file from monopolizing the worker.

## Admit one observation per response

Pin fixtures to Codex `rust-v0.180.0`. These [rollout tags](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/history/src/rollout_payload.rs#L50-L91) and [usage fields](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/protocol.rs#L2657-L2701) are internal. Inspect each record's shape because a resumed session may span CLI versions. Tolerate additional fields. Flag incompatible usage shapes.

Decoder 3 requires JSON objects for the envelope, the `token_usage_record` and `event_msg` payloads and the response's `usage`. Read diagnostic `info`, `token_usage` and `usage` only as object markers when applicable. Decode escaped field names before checking for duplicate recognized keys. A positional array cannot establish ownership, supply counts or link a diagnostic to a response. Record an `InvalidRecord` gap at the envelope time when known. A named payload with a unique, valid foreign `thread_id` still identifies inherited history even if its counters are incompatible.

| Evidence | Decision |
| --- | --- |
| Top-level `type = token_usage_record` | Read the envelope [UTC timestamp](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/rollout/src/recorder.rs#L2314-L2346), `payload.response_id`, optional `payload.model` and `payload.usage`. |
| `turn_token_usage`, `thread_token_usage` | Ignore these [running totals](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/state/session.rs#L262-L301). A turn can contain several responses. |
| `compacted` with `payload.latest_token_usage_record`, inherited history or replayed notifications | Skip snapshots and references. Count a compaction request or subagent response with its own eligible record once. |
| `event_msg` with `payload.type = token_count` | Treat `info.total_token_usage` and `info.last_token_usage` as diagnostics only. [Snapshots can be replayed or estimated](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/protocol.rs#L2246-L2252). Flag history with only legacy usage as incomplete. |
| Other event forms, including [Guardian completion events](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/rollout/src/policy.rs#L141-L155) | Never add a second stream of counters. Flag usage that lacks a corresponding eligible record. |

Reject missing or blank response IDs, invalid times and malformed counters. Never construct identity from counts, timestamps or line offsets. Two identical requests can incur separate charges. Ignore inherited records whose `payload.thread_id` differs from the owning thread in the canonical filename. A revert changes visible history without undoing previously observed work.

A `ResponseKey` is a keyed digest of the response ID within the selected scope, independent of file, turn and thread. Match duplicates across archives, forks and rescans. Preserve the earliest valid observation when otherwise identical copies have different timestamps and flag uncertain attribution. Quarantine conflicting counts or models for the same key and invalidate affected totals.

A `UsageFact` contains that key, UTC milliseconds, a recognized model key or unknown marker, quality flags and the six usage counters. Require nonnegative integers. Check that cached reads plus cache writes fit inside input, reasoning fits inside output and total equals input plus output. Count `total_tokens` once. Reasoning already contributes to output. Apply the schema's zero default for omitted `cache_write_input_tokens` only for compatible records.

## Define a period

Capture an exclusive UTC cutoff and the Windows time zone once per query. Convert each retained instant before the cutoff to its local calendar date using the rules for that instant. **Today** includes the cutoff's local date. **7 days** includes that date and the previous six dates. **This month** starts on the first local day of that month. Recompute at local midnight and after clock, zone or resume events. Calendar comparisons handle both occurrences of a repeated hour and days shorter than 24 hours. Use record time even when indexing happens later.

## Estimate the API equivalent

Bundle a versioned catalog with source URLs, effective UTC intervals, explicit model aliases, context thresholds and [Standard API text prices](https://developers.openai.com/api/docs/pricing). Match each response by recorded model, timestamp and applicable context bracket before aggregation. A missing or ambiguous match leaves that response unpriced. On a catalog update, recompute estimates from retained facts. Never fetch prices at runtime.

This comparison excludes tool fees, discounts and subscription credits. It estimates the reference cost of the observed tokens independently of the actual billing route. The record lacks cache lifetime. For models with multiple write prices, use the published 30-minute write rate as an explicit reference assumption. If any nonzero category lacks an applicable rate, exclude the entire response from the priced subtotal.

Use the [cache accounting rules](https://developers.openai.com/api/docs/guides/prompt-caching) with integer microdollars per million tokens. Accumulate checked `u128` products in trillionths of a dollar. Round once at presentation, using ties to even.

```text
ordinary = input - cached_input - cache_write_input
amount   = ordinary * input_rate + cached_input * read_rate
         + cache_write_input * write_rate + output * output_rate
USD      = sum(amount) / 1_000_000_000_000
```

For a synthetic test, take 12,000 input tokens including 4,000 reads and 7,000 writes, plus 2,600 output including 600 reasoning tokens. With respective ordinary, read, write and output rates of $2, $0.20, $2.50 and $10 per million, expect **14,600 tokens and $0.0463**. Two distinct responses yield $0.0926, rounded to $0.09. Replaying the same response changes neither total.

## Report coverage

Return a `UsageSnapshot` with scope, period, cutoff, indexing progress, observed and priced token counts, estimated subtotal, catalog revision, assumptions and gap reasons. Distinguish disabled indexing, unknown results, partial observations and a finished scan of accessible evidence. Record gaps against their affected dates when known. An unreadable source of uncertain age can affect every retained period.

A valid empty scan can yield zero. Missing data cannot. Keep valid tokens when a price is missing. Mark a subtotal covering only some responses as partial. Leave the amount unknown when no observed work can be priced. Surface arithmetic overflow without wrapping.

---

[Architecture overview](README.md) · [Next · Storage](06-storage.md)

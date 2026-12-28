# Codex integration

The worker in `runtime/sync.rs` uses `src/codex/` to read the active account through the installed [Codex App Server](https://developers.openai.com/codex/app-server/). Codex owns credentials and service requests. WinPrompt never starts a Codex thread or turn, requests inference, grants approvals, calls a private endpoint or consumes credits.

## Contract and process lifetime

The [runtime reducer](02-runtime.md) schedules one refresh burst or explicit login at a time. Every command and observation carries a generation and request ID. The worker returns an in-memory `AccountSnapshot` with observation time, account state, optional plan, quota buckets, credit information and optional account activity. Each read can fail independently. The reducer owns freshness, coalescing, retries and cancellation.

The runtime uses `platform/process.rs` for child lifetime and browser handoff. Each operation gets a short-lived child. The Codex adapter receives only a transport and a browser callback.

1. Resolve a trusted installed `codex.exe` to an absolute path. Reject shell wrappers and working-directory lookup. Use a neutral working directory and the intended user's Codex home. Pass a minimal environment for Windows and the supported Codex configuration. Never inject credentials, issuer overrides or command strings.
2. Use `std::process::Command` with separate arguments `app-server --listen stdio://`, private pipes and no console. Start suspended, assign the child to a private [Windows job](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) with kill-on-close, then resume its main thread. If assignment or resume fails, terminate and reap the suspended child. Keep unrelated handles non-inheritable. See the [startup race and Rust API choice](08-rust.md).
3. Drain stderr separately without recording it. Isolate blocking pipe I/O from cancellation and [deadlines](07-verification.md). On completion close stdin, allow a bounded exit and close the job even when the direct child has exited. This releases pipes held by descendants. Cancel blocked queue sends, reap the child and join I/O helpers. Never terminate another Codex instance.

## Compatibility and transport

The installed baseline is `codex-cli 0.180.0`. Use the [versioned schemas](https://github.com/openai/codex/tree/rust-v0.180.0/codex-rs/app-server-protocol/schema/json) and verify supported builds with `codex app-server generate-json-schema --out <dir>` during development.

Probe `--version` when the selected binary changes. Try this profile on stable 0.x releases from 0.180.0 onward. Ignore SemVer build metadata. Reject malformed output, prereleases, older versions and a new major until reviewed. Cache only a successful probe for the same binary. A matching version permits the handshake. Each session must still verify the home, provider and required account methods. Only advertise builds after a real smoke test. On incompatibility, check for updates to Codex CLI and WinPrompt, then select **Retry**.

Use UTF-8 JSON Lines, one JSON-RPC message per line, omitting the `jsonrpc` member. Flush each write. Correlate replies by connection-local RPC ID independently of the reducer's request ID. Dispatch interleaved notifications separately. Reject unexpected server requests with a protocol error. Malformed envelopes, oversized frames and premature EOF end the burst.

1. Send `initialize` once with WinPrompt's own `clientInfo` and `capabilities.explicitGatewayOauth = true`. Leave experimental features off. Await success, check the reported `codexHome` when available, then send the `initialized` notification.
2. On this profile call [`account/gatewayOAuth/read`](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/app-server/README.md#gateway-oauth-sign-in) without a provider override. This confirms support for explicit authorization. Require the built-in `openai` provider and `required = false`. A custom [usage route](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/app-server/README.md#provider-spend-in-account-usage-reads) can return gateway spend. This check selects a supported configuration and still relies on trusted Codex settings. Stop on failure. Only a separately verified older profile with equivalent first-party routing and browser safeguards may omit the probe.
3. Call [`account/read`](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/app-server-protocol/schema/json/v2/GetAccountResponse.json) with `refreshToken = false`. With a null account, `requiresOpenaiAuth` distinguishes sign-in required from a provider without that requirement. Skip ChatGPT subscription reads for `apiKey`, third-party and unknown auth modes. Accept unfamiliar plan names on supported ChatGPT accounts. A plan label never determines which windows exist.

## Explicit browser sign-in

Require an explicit `account` field on every account read, including the read after login and the identity check around a quota request. Recognize signed out only when `account` is null, `requiresOpenaiAuth` is true and neither a user ID nor workspace routing is present. A missing account or contradictory owner data is a protocol failure. Clear unverified observations and never infer permission to open a browser from an incomplete reply.

Reuse [Codex authentication](https://developers.openai.com/codex/auth/) by default. Only a user action starts `account/login/start` with `type = chatgpt`. Explain that signing in affects other clients sharing this Codex home. Respect managed restrictions. Never read credential files, collect API keys, switch workspaces or call logout.

If a previous request is still draining, show **Preparing sign-in…** and allow cancellation from the widget and tray. Discard queued work on lock, suspension, fullscreen or presentation. A browser flow that has already started has its own cancellation and timeout. Changing or losing the underlying saved permission cancels the active query too.

Keep the child alive for its loopback callback. Validate the returned type and `loginId`. Parse `authUrl` and check its exact HTTPS origin and redirect against the profile. The [default issuer](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/login/src/server.rs#L80) is `https://auth.openai.com`. The [callback](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/login/src/server.rs#L225-L251) uses `http://127.0.0.1:<port>/auth/callback`. Reject unexpected origins, userinfo and malformed or duplicate redirects. The host opens the unchanged URL once through the default browser outside the job. Keep URLs out of logs.

Run the browser handoff on a temporary COM STA helper with [ShellExecuteExW](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecuteexw) and `SEE_MASK_NOASYNC`. Recheck cancellation before opening. Never block the UI or transport deadline path on a shell extension. Match `account/login/completed` to the pending login, then reread the account after success. On cancellation, timeout or browser failure request `account/login/cancel` for that login before cleanup. Ignore late completions.

## Normalize a successful read

For ChatGPT call [`account/rateLimits/read`](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/app-server-protocol/schema/json/v2/GetAccountRateLimitsResponse.json) without a thread ID. Set [`excludeResetCreditDetails = true`](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/app-server-protocol/schema/json/ClientRequest.json#L1846-L1865) where supported to avoid an extra lookup.

| Service fields | Interpretation |
| --- | --- |
| `rateLimitsByLimitId`, `rateLimits` | Prefer the keyed map. Fall back to the single bucket when unavailable. Never add the mirror or merge distinct buckets. |
| `primary`, `secondary` | Both are optional. Identify windows by bucket and slot. Read duration from `windowDurationMins`. Leave missing durations unknown. |
| `usedPercent`, `resetsAt` | Remaining is `clamp(100 - usedPercent, 0, 100)` using widened arithmetic. Reset times are Unix seconds. A passed deadline triggers revalidation. |
| `credits`, `rateLimitResetCredits` | Keep balance, availability and unlimited status separate from earned resets. Use `availableCount` even when the detail list is incomplete. |
| `individualLimit` | Preserve exact decimal amounts and units. Older omitted units mean credits. Use `remainingPercent` directly for finite caps. Ignore the placeholder percentage for unlimited caps. |
| `ordinaryUsageAllowed`, `spendControlReached`, `rateLimitReachedType` | Preserve explicit service decisions and unknowns. Percentages alone cannot establish blocking or recovery. |

Retain valid fields when another field is missing or invalid. Missing values stay unknown. An unsupported optional method disables only that feature. Optional [`account/usage/read`](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/app-server-protocol/schema/json/v2/GetAccountTokenUsageResponse.json) without a thread ID reports account activity. Never combine it with [device totals or API estimates](05-usage.md).

Treat optional account activity as a separate observation with its own loading state. Read it only on a specific request, never on every quota poll. Preserve service dates as supplied. Missing daily buckets or unknown day boundaries rule out an exact local-period comparison. The API-key path can still use the independently enabled local counter.

## Account changes

The active snapshot belongs to a verified read. Display names and plan labels do not establish identity. If the CLI supplies no stable workspace identity, do not carry a quota from a previous connection into a new account observation. Keep a missing optional field distinct from a failed read and from an empty service response.

Treat `account/updated` and `account/rateLimits/updated` as hints during this connection. An initial `workspaceRoutingReady` can concern the same owner. Never assume notifications cover other processes. Recheck identity after conflicting observations. Compare user and workspace identifiers separately when available. Discard mixed results and invalidate the generation on account, workspace or home changes. Reject superseded replies. Retain stale values only for a confirmed unchanged scope. Clear them on sign-out or uncertain ownership. [Storage rules](06-storage.md) exclude account snapshots and raw RPC traffic.

---

[Architecture overview](README.md) · [Next · Usage](05-usage.md)

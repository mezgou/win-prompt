# Data and copy

Use English throughout WinPrompt. Generate visible text, accessible names and details from the same observation. Follow the [layout](02-layout.md) and [interaction](05-interaction.md) rules.

## Account and allowance

For a verified ChatGPT session, use the [provider artwork](08-identity.md) in the summary. In `Account details` show the reported plan, such as `Plus` or `Pro`, on a separate `Plan` row. Preserve unfamiliar names. Omit the row and its tooltip suffix when the plan is unknown. Never infer windows from the plan.

The header opens `Account details`. When several [quota buckets](../architecture/04-codex.md) exist, list their names or fallback IDs under `Limits`. Default to `codex`, otherwise the first ID alphabetically. Identify the selected source and retain it within the verified account and workspace while available. Switching changes only the displayed allowance. Never combine buckets or switch workspaces.

Show reported windows once, shortest first. Put unknown durations last. Preserve service order for ties.

| Reported duration | Expanded | Compact |
| --- | --- | --- |
| 300 minutes | `5-hour limit` | `5h` |
| 10,080 minutes | `Weekly limit` | `Week` |
| Other known duration | `24-hour limit` or `90-minute limit` | `24h` or `90m` |
| Unknown duration | `Primary limit` or `Secondary limit` | `Primary` or `Secondary` |

Show **remaining** allowance throughout. At 26% used, display `74%` and announce “5-hour limit, 74 percent remaining.” Match every progress indicator to that percentage. Keep `0%` and `100%` for known endpoints. Use `—` for unknown values. Say `Limit reached` only with explicit service confirmation. An empty successful response means `No limits reported`.

## Reset times and balances

Use the supplied reset instant. Show the largest two adjacent units, dropping zero units and rounding down. Examples include `Resets in 2h 43m`, `Resets in 3d 12h` and `Resets in 8m`. Below one minute use `Resets in under 1m`. Provide local date and time in details. Use `Reset time unavailable` for a missing timestamp. At the deadline show `Checking reset…` while refreshing and `Reset unconfirmed` if unresolved. Never refill a percentage locally.

| Service evidence | Copy |
| --- | --- |
| Known balance | `Credits remaining` with the reported balance or explicitly confirmed `Unlimited` |
| Credits available without an amount | `Credits available` |
| Finite individual cap | `Spending limit` with reported remaining percentage and exact units, such as `$24.50 of $100.00 used` |
| Explicitly unlimited cap | `No spending cap` |
| Earned resets | `1 reset available` or `2 resets available` |

Keep balances, caps and earned resets distinct. A balance can stand alone when no timed window exists. Never treat credits as dollars.

## Usage on this PC

Use `Today`, `7 days` and `This month` for the local day, today plus six previous dates and the calendar month to date. Update both measures and the tooltip together. When **Show API in Compact** is checked, use `API · Today`, `API · 7 days` or `API · Month`. Leave quotas unchanged.

| Label | Example | Details |
| --- | --- | --- |
| `Tokens · This PC` | `1.24M` | `1,240,000 tokens` |
| `API equivalent` | `≈ $12.84` | `Estimated at standard API text rates. Your actual charges may differ.` |

Explain the [local scope](../architecture/05-usage.md) in details. “Includes available Codex history on this PC across accounts using the selected folder.” Include the rate catalog date and the 30-minute cache write assumption where applicable. Keep optional `Account activity` separate.

Use decimal points and comma grouping. Abbreviate tokens from 1,000 with decimal `K`, `M`, `B` or `T`. Keep up to two fractional digits, trim trailing zeros and promote a rounded 1,000 to the next unit. Show exact counts in details. Round estimates once to cents, ties to even. Use `< $0.01` for positive subcent values. A completed empty scan gives `0` and `≈ $0.00`.

## Independent states

Follow [runtime freshness](../architecture/02-runtime.md) and [consent](../architecture/06-storage.md) for each source. A failed quota refresh leaves valid device totals available.

| Condition | Required copy and behavior |
| --- | --- |
| First use | Offer `Connect to Codex` and `Enable local history` separately. |
| CLI missing or incompatible | Use `Codex CLI not found` or `Unsupported Codex version`. |
| Account loading or signed out | Use `Checking limits…` or offer `Sign in with ChatGPT` as appropriate. |
| Browser sign-in | Show `Continue in your browser` with `Cancel sign-in`. After a failure offer sign-in again. |
| API key or unsupported provider | Use `ChatGPT limits unavailable`. Local usage remains optional. |
| Refresh failed | Say `Offline` only when confirmed. Otherwise use `Couldn’t update limits`. Retain verified same-scope values with `Last updated 10:42 AM`. Add the date for older days. |
| Ownership uncertain | Clear previous account values immediately. Use `Account unavailable`. |
| Local scan underway | Use `Indexing history…`. Qualify any provisional values as `Partial`. |
| Gaps or missing prices | Mark affected subtotals `Partial`. Explain `Priced 900,000 of 1,240,000 tokens` when only pricing is incomplete. Keep valid tokens. If nothing can be priced use `—` and `Pricing unavailable`. |
| Local folder changed | Clear local values and request `Confirm history folder`. |
| Local read failed | Use `History unavailable` or mark valid previous totals `Stale` for the same scope and period. |

Never rely on the approximation sign to convey missing evidence. If Compact cannot qualify an affected value, replace it with `Partial`, `Stale` or `—`. Expose the reason and last successful observation in details.

---

[Design overview](README.md) · [Next · Interaction](05-interaction.md)

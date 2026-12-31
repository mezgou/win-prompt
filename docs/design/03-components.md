# Components and secondary views

Use one rounded surface with a stable header, an allowance region and a local usage region. Use the same components for every subscription. [Layout](02-layout.md) controls their geometry and [data and copy](04-data-and-copy.md) controls the values.

## Connection header

For a verified ChatGPT session, the [official ChatGPT logo](08-identity.md) forms one Account button. Use the white Blossom in the compact capsule. Keep the plan in its own `Plan` row in Account details. For a disconnected account, show WinPrompt's own mark and `WinPrompt` label. Use `API key` only for a confirmed key session, with the WinPrompt mark.

A single bucket needs no extra line. For several buckets, add the current source below the connection name, increase the header and card height by the same measured amount and show a small disclosure cue. Account details provides the selector. Preserve every bucket's own timing and credit units.

| Target | Resting appearance | On activation |
| --- | --- | --- |
| Account | Provider artwork or text fallback | Replace summary with Account details. |
| Collapse | Opposing diagonal arrows pointing inward within a single disc | End the current expanded visit. Use [presentation rules](05-interaction.md) to choose the destination. |

Collapse is the only action on the right. Give its disc a subtle white wash on hover, an inset shadow on press and an immediate outline for keyboard focus. Use `Account details` and `Collapse` as the two header tooltips. Append a known plan to the first tooltip, for example `Account details · Plus`. Include it in the accessible name. Reserve the space between the buttons for dragging.

## Allowance row

The number, time-window label, reset line and bar describe one quantity. The number means **percentage remaining**. Make this explicit in the accessible name, hover text and Account details. Keep the row read-only. Do not assign clicks to a reset timestamp or offer a credit-consuming action.

- Clip the track to a capsule. The filled length is `track width × remaining / 100`, from the left. At 74% on a 324 DIP track the endpoint is 239.76 DIP from the track's start. At 38% it is 123.12 DIP.
- Use the silver fill with a small highlight at its leading end. Limit the glow to the immediate vicinity of the filled area. Neither glow nor rounded caps should imply extra allowance. At zero show only the track. At 100% close the entire track.
- If an amount is unknown, remove the fill and track and use status text. If a past reading remains valid for the same account, mute it and replace the countdown with the observation time. Suppress stale warning colors.
- For a balance without a denominator, pair the amount with `Credits remaining` and omit the progress bar. With finite caps, keep the exact units and usage in details. Put additional earned resets in details even when the primary allowance is empty.

## Period and statistics

The segmented control is one mutually exclusive choice. Use a dark recessed base, with one highlighted inset capsule and a brighter, heavier active label. Divide the full width equally. Inactive segments retain enough contrast to read. Neither press nor selection moves the baselines. There is no separate Apply action.

Keep the two footer values anchored to the same observation. The left button opens the token section of Usage details. The right button opens the price section. Hovering the left value reveals the exact count. Hovering the amount explains the estimate and any coverage issue. All information available on hover is also reachable by explicit activation.

If only some tokens can be priced, change the right caption to `API · Partial` and show the qualified subtotal. For incomplete token coverage, add a shared `Partial history` line above the two values and increase the card height. Never let a state label displace one number's baseline.

## Capsule and tray

The capsule reads left to right as service identity, available quota windows and an outward arrow. **Show API in Compact** adds the selected period and cost estimate before the arrow. The whole surface invokes Open WinPrompt. Each 20 DIP ring starts at twelve o'clock and proceeds clockwise for the remaining fraction. Use a 2.4 DIP stroke. Avoid a falsely closed ring near 100% by trimming cap overdraw. Keep the percentage as text even on a full ring.

Show the same period and account selection as Expanded. If the current source is ambiguous, add a short source identifier or use a wider measured capsule. Preserve the full selection in the tooltip. When verified values become stale, replace the affected group with `Limits` and `Stale`. The optional estimate stays in place when independently available.

The tray always uses the [WinPrompt icon](08-identity.md). Keep the 16 px mark clear. Where a separate activity ring fits without covering the panes, use it for the smallest fresh comparable finite percentage in the selected bucket. The tooltip names its window and includes the other available limits. Use the solid WinPrompt mark while connecting, when disconnected and for balance-only or unavailable data. An unknown value must never look like an empty ring. Update the bitmap only when its visible pixels change. Keep the menu available on rendering failure.

## Inline views

Use the current card width and anchor. Replace the summary body. Make Back the first action and use a short heading. Keep Back fixed during vertical scrolling. Restore the invoking control and period on return. Do not create another floating window for details.

| View | Order and purpose |
| --- | --- |
| Account details | Service, separate `Plan` row when known, selected limit source, remaining windows with exact local reset times, explicit service restriction if present, credit or spending details, last successful check, applicable account actions. |
| Usage details | Current period and local dates, exact observed tokens, category breakdown when known, API estimate, priced fraction, catalog date, assumptions and history controls. Give initial emphasis to the invoked section. |
| Account activity, when available | Separately requested service summary. Keep its dates and scope visible. Do not add it to local counts. |
| Recovery | Explain the affected source, show a single useful action such as `Retry` or `Confirm history folder` and preserve Back. Another working source stays accessible. |

When showing a breakdown, list ordinary input, cache reads, cache writes and output as the additive rows. Show reasoning as a labeled subset of output. [Accounting rules](../architecture/05-usage.md) determine whether each value is available.

## First use and consent

Keep the two source decisions independent. Use the header and one short explanation per region. Hide absent meters and the disabled period selector until their source can provide values. The user can close the widget or skip either path without losing the other.

| Situation | Explanation | Action |
| --- | --- | --- |
| Account disconnected | “Use your installed Codex session to check your limits.” | `Connect to Codex` |
| Signed out | “Signing in also updates other clients using this Codex folder.” | `Sign in with ChatGPT` |
| Awaiting browser | “Finish signing in in your browser.” | `Cancel sign-in` |
| Local history off | “Read up to 35 days of local Codex usage across accounts in this folder. WinPrompt saves counts and keeps conversation text out of its index.” | `Enable local history` |
| Disable local history | “Remove WinPrompt's local usage index? Your Codex files will stay on this PC.” | `Cancel` or `Disable and clear` |

Show the selected folder privately in the consent view before enabling access. Never put its path in a tray tooltip. The menu routes to the same disclosure before the first read. Keep destructive confirmation focused on Cancel by default. Disconnecting from Codex leaves its stored sign-in intact.

---

[Design overview](README.md) · [Next · Data and copy](04-data-and-copy.md)

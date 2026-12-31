# Layout and adaptation

The measurements describe the visible outer shape at 100% Windows text size and 100% widget scale. All coordinates are DIP from its top-left corner. Shadows are outside that box. Use [the same measured geometry](../architecture/03-windows.md) for drawing, hit testing and accessibility. Determine dimensions from service evidence before laying out controls.

## Select the form

| Active evidence | Expanded | Compact | Main content |
| --- | --- | --- | --- |
| Two timed windows | 376 × 400 | 272 × 60 | Two equal rows and two rings |
| One timed window | 376 × 336 | 200 × 60 | One larger row and one ring |
| Only a finite spending cap | 376 × 336 | 200 × 60 | One percentage with source units in details |
| Only a balance or unlimited state | 376 × 336 | 200 × 60 | Amount or status and unit, no invented track |
| No usable quota, sign-in or setup | 376 × 336 minimum | 200 × 60 | Action or status, plus independent local usage |

The one-window form gains a larger number, a thicker bar and more room around the reset text. Its height decreases by 64 DIP. It does not leave an empty second row. If the count is temporarily unknown during a same-account refresh, preserve the last measured form. Discard previous values on an identity change.

When timed windows and balances coexist, keep timed windows in the summary and expose related credit and spending information in Account details. A confirmed blocking decision takes priority over decorative space. Insert a status line above the affected region and increase height accordingly. Multiple services are selected one at a time. Show the selected limit name in the header or a dedicated line as described in [Components](03-components.md).

## Expanded geometry

The two-window and one-window cards share a 324 DIP content width, 26 DIP side insets and an anchored footer. The header ends 20 DIP from the right edge.

```text
Two windows                         One window
┌──────────────────────────────┐    ┌──────────────────────────────┐
│ ChatGPT                  ↘↖  │    │ ChatGPT                  ↘↖  │
│                              │    │                              │
│ 74%     5-hour limit         │    │ 38%     Weekly limit         │
│         Resets in 2h 43m     │    │         Resets in 3d 12h     │
│ ━━━━━━━━━━━━━━━━━━━───────── │    │ ━━━━━━━━━━━───────────────── │
│                              │    │                              │
│ 38%     Weekly limit         │    │ Today    7 days   This month │
│         Resets in 3d 12h     │    │                              │
│ ━━━━━━━━━━━───────────────── │    │ Tokens · This PC  API equiv. │
│                              │    │ 1.24M         │   ≈ $12.84   │
│ Today    7 days   This month │    └──────────────────────────────┘
│                              │
│ Tokens · This PC  API equiv. │
│ 1.24M         │   ≈ $12.84   │
└──────────────────────────────┘
```

The sketch shows reading order. Use the complete [English labels](04-data-and-copy.md) and the precise boxes below. A position is `(x, y)`. Dimensions describe the layout box before glyph overhangs.

| Region | Two-window origin | Single-window origin | Width × height |
| --- | --- | --- | --- |
| Header | (20, 20) | (20, 20) | 336 × 36 |
| Opening number | (26, 72) | (26, 76) | 104 × 60 or 110 × 76 |
| First label and reset | (138, 84) | (144, 94) | 212 × 41 or 206 × 41 |
| First track | (26, 142) | (26, 164) | 324 × 6 or 324 × 8 |
| Second number | (26, 166) | Omitted | 104 × 60 |
| Second label and reset | (138, 178) | Omitted | 212 × 41 |
| Second track | (26, 236) | Omitted | 324 × 6 |
| Period selector | (26, 266) | (26, 202) | 324 × 38 |
| Footer | (26, 324) | (26, 260) | 324 × 52 |

The Account button starts at x = 20. The [ChatGPT artwork](08-identity.md) measures about 117.5 × 36 DIP including clear space, so the first painted pixel aligns near x = 26. Allow up to 236 DIP for a textual account label. The single Collapse target at (320, 20) measures 36 × 36 DIP and contains a centered 32 DIP disc. The entire gap between Account and Collapse is draggable. At standard width this leaves at least 64 DIP of clear space from x = 256 to the start of Collapse.

Within each limit row the label uses 20 DIP, a 3 DIP gap and 18 DIP for reset information. A 12 DIP history symbol precedes reset copy by 5 DIP. Keep the descriptive column aligned across rows even when percentages differ in length. When a value reaches `100%`, expand the digit column and start all labels at x = 148 for two windows or x = 170 for one. Keep at least 10 DIP clear after the percent sign and measure again when font metrics change.

The selector begins at `height − 134`. Inset its selection by 3 DIP, leaving three 106 × 32 segments. Give each segment the full height of its hit area. The footer begins at `height − 76` and ends 24 DIP above the bottom edge. Split it into two 162 DIP targets at x = 188. Left-align the values at x = 26 and 212. Draw a 1 DIP separator at x = 188. The two number baselines coincide.

## Compact geometry

The entire capsule is a single button. Visual groups have no independent click or focus targets. Align the 24 DIP mark, 20 DIP rings and 16 DIP arrow symbol on y = 30. The visible mark begins at x = 20. Draw the complete 48 × 48 DIP Blossom asset at (8, 6), preserving its built-in margins. A two-line value stack is 35 DIP high.

| Element | Two windows, x | One window, x |
| --- | --- | --- |
| Visible mark | 20 | 20 |
| First ring and text | 72 and 100 | 72 and 100 |
| Second ring and text | 154 and 182 | Omitted |
| Open icon | 236 | 164 |

With **Show API in Compact**, use 368 × 60 for two windows or 336 × 60 for one. Keep both rings in place in the two-window layout. In the single-window layout move the ring and text to x = 84 and 112. Start the API group at x = 242 or 192 respectively.

Keep at least 8 DIP between groups and place the open icon 36 DIP from the right edge. Reserve the trailing icon and read numbers before allocating spare space. Expansion keeps the saved corner fixed at either width.

On first placement, use the primary monitor's work area and a bottom-right anchor 24 DIP from both edges. Prefer the user's saved anchor thereafter. Start snapping within 12 DIP of a work-area edge, leaving a 12 DIP inset. Release the snap beyond 20 DIP to avoid jitter. Use Windows' own drag threshold before evaluating snapping.

## Widget scale

[Widget scale](05-interaction.md#tray-and-context-menu) changes the entire surface, including details. Divide the physical work area by the product of monitor DPI / 96 and the selected widget factor. Measure the layout in that space, applying Windows text size to typography independently. Draw at the combined scale and round each shared edge once. At 96 DPI with standard text and enough space, the 376 DIP card measures 301, 376 or 451 px at 80%, 100% or 120%. At 120 DPI the same choices give 376, 470 or 564 px.

Keep the saved corner, offsets and snap distances in monitor DIP. Use the final pixel size for both drag preview and release. Clamp the window to the work area without rewriting its anchor. A size change during motion settles immediately at the destination form. Use the new outline and scrolled bounds for the native region, pointer, keyboard focus and UI Automation.

## When content does not fit

1. Measure the actual typeface, text scale, digits and labels in the available layout space.
2. Measure `100%` in the current typeface. Shift the labels as a group first. If they still do not fit, move supporting text below the value. If a single limit's larger figure cannot fit even on its own line, use the standard two-window figure style at the full Windows text size. Never reduce a user-requested text enlargement to force the original dimensions.
3. Put long plan or bucket names on their own line before clipping. If a name must be shortened, truncate only descriptive text and expose the full version through detail and accessibility. Preserve signs, units, decimal digits and time qualifiers.
4. Increase width within the available work area, then grow vertically. Stack footer values when necessary. Let the period group use equal full-width rows at large scale. For Compact, drop the decorative mark, widen the capsule, then allow an extra line. Keep limits, the optional estimate and the open action reachable.
5. Constrain the final surface to the work area. In exceptional layouts keep Back or the header reachable and scroll the body with wheel, touch and keyboard. Ensure focus scrolls into view. Never leave targets outside the interactive shape.

---

[Design overview](README.md) · [Next · Components](03-components.md)

# Motion and accessibility

Keep the widget anchored while its contents change. Automatic transitions must preserve typing focus and leave Narrator's current reading uninterrupted.

## Anchor and timing

Grow inward from the saved monitor corner and work-area offsets. For a bottom-right anchor, the right and bottom edges stay still. Clamp only as needed to keep controls reachable.

With two quota windows, Compact at 272 × 60 DIP expands to 376 × 400 DIP. With one, the endpoints are 200 × 60 and 376 × 336 DIP. Showing the API estimate widens Compact to 368 or 336 DIP respectively. The corner radius changes from 30 to 36 DIP. Use the measured [layout](02-layout.md) when content or text scale changes. Never stretch text.

Use cubic Bézier curves for geometry and linear fades for opacity. Deceleration uses `(0.2, 0, 0, 1)`. The shorter return uses `(0.4, 0, 0.2, 1)`.

| Change | Duration | Treatment |
| --- | --- | --- |
| Compact → Expanded | 220 ms | Decelerate the rounded clip outward. Fade the compact labels out over the first 60 ms. Reveal the header, limits and totals together from 60 to 180 ms. |
| Expanded → Compact | 180 ms | Use the return curve. Fade the expanded content out in 60 ms and reveal the compact summary during the final 90 ms. |
| Period selection | 140 ms | Move the selection background with deceleration. Set the selected state and replace both totals together immediately. Keep the allowances still. |
| Updated allowance | 160 ms | Update the percentage and accessible value immediately. Ease the bar or ring to the new endpoint only within the same quota window. |
| Hover or press | 80 ms | Fade the interactive fill. Show keyboard focus immediately. |

Never interpolate digits, count up from zero or sweep a bar through a reset. Replace an expired or unavailable value directly. If period totals are pending, retire the previous pair before showing the new period. Never leave old values under a new label.

## Interruption and idle behavior

Follow the [window policy](../architecture/03-windows.md). Pause automatic switching during a drag or open menu. Reverse from the currently displayed shape when the destination changes. Scale duration to the remaining distance and discard obsolete completions. Session lock, disconnection, presentation mode or fullscreen suppression hides the widget immediately.

Keep visible controls, hit regions and accessibility bounds aligned. Suppress activation of a moving target if alignment cannot be maintained. If the transparent area intercepts outside clicks, switch geometry immediately and fade content inside the final shape. Do not leave an invisible expanded window over another application.

The [Animations submenu](05-interaction.md#tray-and-context-menu) controls form transitions, period selection, pointer feedback and any meter interpolation together. **System** follows the [Windows animation setting](https://learn.microsoft.com/en-us/uwp/api/windows.ui.viewmanagement.uisettings.animationsenabled) by default. **On** opts into motion in WinPrompt alone. **Off** always skips it. High contrast suppresses motion in all three modes.

When motion becomes disabled, show the final state immediately and cancel the next frame. Re-enabling motion affects only subsequent changes. Stop compositor animations when settled. No breathing glow, shimmer, looping spinner or frame timer runs at rest. Refresh a visible countdown only when its text changes. Hidden widgets submit no frames.

## Keyboard and UI Automation

Follow the [interaction rules](05-interaction.md). Draw a 2 DIP focus outline with a 2 DIP gap inside the clip. Show it for keyboard navigation and explicit UI Automation focus or activation, even if the target stays the same. Pointer presses and pointer scrolling hide the outline. Back follows the input used to return. Hover, pointer exit, data refresh and replacement of a missing target preserve the current cue policy. Keep period selection visible independently.

Always outline the focused target in high contrast or when Windows requests persistent keyboard cues or keyboard access. Hiding the outline leaves logical focus, tab order and UI Automation focus intact.

Expose [UI Automation patterns](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-controlpatternmapping) for each action. Use Invoke for buttons and SelectionItem for periods. Keep automation IDs stable across refreshes. Back restores focus to the opener when available.

| Target | Accessible behavior |
| --- | --- |
| Account | Button. Include the provider label and current plan or connection status. |
| Collapse | Button. The diagonal arrows are decorative. |
| Contextual account or recovery action | Include the action currently available. Give a shared retry or reload button one tab stop and one automation ID. |
| Period | One tab stop. Expose `Today`, `7 days` and `This month` as [radio buttons](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-supportradiobuttoncontroltype). Arrow keys select a neighbor. |
| Tokens · This PC | Button. Include the full count and period. Open Usage details at Tokens. |
| API equivalent | Button. Include the period, currency and estimate status. Open Usage details at API equivalent. |

Compact exposes one **Open WinPrompt** button with its summary in the accessible description. In Expanded, expose each known limit as a [read-only range](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-implementingrangevalue) from 0 to 100. A typical reading is “5-hour limit, 74 percent remaining, resets in 2 hours 43 minutes.” Give the Weekly limit its own entry. Use text for unavailable values. Omit duplicate graphics and outgoing visuals. Announce meaningful status changes once, without speaking every countdown tick.

If an action disappears, restore the first visible header control before handling further keyboard input. Enter and Space require a visible target. Preserve the selected summary opener across nested history confirmation and the return from Usage. Radio group focus and the selected tab stop must follow the same item. During [settings review](05-interaction.md#review-changed-settings), retire underlying widget fragments. Only the native dialog can confirm a reload.

## Scale and contrast

Recompute pixels, hit regions and screen bounds together after a monitor change. Apply [Windows text scaling](https://learn.microsoft.com/en-us/windows/apps/design/accessibility/accessible-text-requirements) separately from DPI. Remeasure labels, wrap supporting text and grow inward before clipping values. Verify keyboard access at 200% text size and across monitors at 100%, 150% and 200% display scale.

Follow the [Transparency preference](01-foundations.md#glass-at-the-perimeter) independently of Animations and Widget scale. Local highlights and opaque Black both block the background completely. Keep the same geometry, controls and focus order when the material changes.

In [Windows high contrast](https://learn.microsoft.com/en-us/windows/apps/design/accessibility/high-contrast-themes) use system window and text colors plus the highlight and highlight-text pair for selection. Remove glow and blur. Preserve selection outlines, percentages and status words. Check Compact and Expanded against bright and dark backgrounds, aiming for at least 4.5:1 for text and 3:1 for essential graphics and focus indicators.

---

[Design overview](README.md) · [Next · Review](07-review.md)

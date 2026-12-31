# Design review

Use the [local preview](preview.html) for proportions, wording and visible states. Use a native Windows build for behavior and performance. Each example uses synthetic data. A review of these examples cannot establish which limits any particular subscription currently has.

## Reference states

| Sample | What must be visible |
| --- | --- |
| Standard, two windows | 74% for five hours, 38% for the week, two reset times, two matching tracks and rings. |
| Standard, one window | One 38% weekly row, a larger number, one ring, no placeholder. |
| Today → 7 days → This month | `1.24M` and `≈ $12.84`, then `6.83M` and `≈ $70.15`, then `21.48M` and `≈ $216.09`. Limits stay fixed. |
| Full limits | Both forms show `100%`. Check the last digit, the full rings and a gap of at least 10 DIP between the percent sign and the adjacent label. |
| Account | Hover or focus the logo to identify the plan. Open it for the separate `Plan` row. Only Collapse appears on the right. |
| Low limits | Amber at 17%, soft red at 4%. Numerals stay white. No animated alarm. |
| Partial pricing, Today | `1.24M` tokens remain valid. Qualify `≈ $9.15` as partial and explain that 900,000 tokens were priced. Compact says `Partial` only with **Show API in Compact** checked. |
| Offline, verified prior observation | Last successful time replaces the reset countdown. No warning color on stale readings. The independently known device estimate stays in Expanded and in Compact when enabled. |

![Two low-quota examples on a dark desktop, with 7 days on the left and Today on the right](figures/low-limits.png)

## Material tests

Place the same observation at the same position on a white desktop, a black desktop, a colorful wallpaper and a moving editor. Switch one variable at a time. Start with Black as the visual baseline.

- **Opaque.** Check at normal viewing distance. Only the upper-left and lower-right arcs catch light. Check for a clear edge without a continuous white stroke or a broad diagonal sheen. The selected segment, the Collapse disc and the thin progress fills remain distinct from the body.
- **With transparency.** Compare the smoked track, thumb and Collapse disc on black, white and a saturated split. Their centers should follow nearby color. Keep the reading surface black and glyphs neutral. Check at least 4.5:1 for small text and 3:1 for arrows and keyboard focus against the material directly beneath them.
- **Motion.** Keep the pointer over 7 days and change from This month to Today with the keyboard. Check the lettering as the curved reflection passes underneath. Interrupt the thumb and form transitions twice. Look for detached highlights, stale controls, text stretch, square corners, focus changes or a jump of the saved anchor. The surface must settle completely.
- **Perimeter.** Inspect the entire arc and its joins at 1:1, then magnify. Compare the offscreen drawing, Composition clip and installed window region in physical pixels at 100% and fractional scales. Check both forms at rest and at the ends of transitions. Test the first covered pixel and its outside neighbor with a second process underneath.
- **Fallback.** On a test desktop, switch Windows transparency off and back on while the widget is visible. Simulate loss and restoration of backdrop support separately. **System** switches between live glass and Black. **On** keeps local highlights while blur is unavailable. **Off** stays Black. Check the same bounds, hit targets and selected menu item in both forms and details during refresh and after restart. Enable a contrast theme and check that system colors carry the hierarchy in every mode. With reduced motion all state changes finish immediately.

Separate decorative improvements from the operational requirements. Accept live glass only when text and focus remain clear, clicks outside the contour reach the underlying application, and [the measured overhead](../architecture/07-verification.md) is acceptable. Keep the opaque path available even after live glass passes.

### Matched synthetic samples

These comparisons combine offscreen Direct2D pixels with synthetic backgrounds and measured Win32 regions. They approximate the soft color transition and edge coverage from the Composition clip geometry. No desktop pixels were captured. Check the [live host backdrop](../architecture/03-windows.md) separately for blur availability, input routing and performance.

The [Transparency](05-interaction.md#tray-and-context-menu) comparison shows live glass, local glass and opaque Black from left to right. The Standard fixture uses a red and blue split at 200% scale. Only the live treatment transmits background color.

![Expanded and Compact on the same split background with live glass, local highlights and opaque Black](figures/transparency-forms.png)

The control rows follow the same order from top to bottom. Look for the curved highlights and inner shading on the thumb and Collapse disc even when the background is fully blocked.

![The same selector and Collapse disc with live glass, local highlights and opaque Black](figures/transparency-controls.png)

### Earlier glass and contour comparison

The left side shows [the earlier renderer](https://github.com/mezgou/win-prompt/commit/e02757f9adcc8667d70b41397892b470c975dc4c). The right side shows the revised controls and outline. Both use the same Standard fixture at 200% scale. Each row pairs the selector with the Collapse disc on black, white or a red and blue split.

![Before and after details of the selector and Collapse disc on three backgrounds](figures/glass-controls.png)

![Expanded and Compact before and after on the same split background](figures/glass-forms.png)

The corner grid shows Expanded before and after, then Compact before and after. The first pair of rows uses 100% scale and the second uses 125%. Each pair shows near-black followed by near-white. Pixels are enlarged five times to expose gaps at the tangent.

![Top-left arcs and their joins on dark and light backgrounds at 100% and 125%](figures/glass-corners.png)

## Additional native cases

These states require fixtures or Windows integration beyond the HTML examples.

| Test | Acceptance condition |
| --- | --- |
| Identity | Compare the system tray icon at 16, 20, 24 and 32 px against the [reference](08-identity.md). Verify ChatGPT artwork stays inside the connected widget. |
| Typography | Inspect the actual font face for large figures, label text and small captions. Repeat the `100%` check with Segoe UI fallback and at larger text scales. |
| Missing plan, extra buckets or very long source name | Source is discoverable, values never merge, controls remain reachable. |
| Credits only, unlimited, key session and signed out | No fabricated denominator, window or reset. Local controls remain independent. |
| Zero, one, five, twenty, twenty-one and one hundred percent | Number, accessible value, fill and threshold agree. Watch for cap overdraw and clipped digits. |
| Expired reset while offline or workspace switch | No jump to 100%. Clear values on uncertain identity. |
| Local history off, indexing, incomplete scan and unknown price | Opt-in stays separate. Distinguish zero, partial and unavailable. |
| External settings change | Stop both sources. Offer one reload action per view, show the effects before applying and default to Cancel. Replace the file a second time and verify the old confirmation closes. |
| Recovery with a graphics outage | Reach review through the tray. Check the cleanup warning, cancel, retry and confirm. Verify a remaining key stays intact without a confirmed removal. |
| Sign-in waiting for a worker | Show a cancellable preparing state. Cancel or suppress the desktop before the worker becomes available. Verify the browser stays closed. |
| Focus after asynchronous changes | Remove a focused command, exercise Enter, traverse a radio group, cancel history removal from Cost and return to the original button. |
| Long amounts and 200% text | Reflow preserves sign, unit, period, qualification and hit regions. |
| Keyboard, Narrator and pointer | Reach the same commands, read each fact once, restore focus after Back and avoid announcements on every countdown. |
| Two monitors, DPI changes, lock and fullscreen | Stay on-screen, respect suppression, restore the right context and never interrupt typing. |
| Transparency, motion and display-driver recovery | Preserve current facts and controls. The tray remains usable after a rendering failure. |

Review at 100%, 125%, 150% and 200% display scaling. Record Windows build, monitor scale, text scale, transparency, motion preferences, observed backdrop behavior, foreground context and test fixture. Compare settled screenshots at matching logical dimensions. Treat glyph rasterization differences separately from real spacing, contrast and clipping failures.

---

[Design overview](README.md) · [Next · Identity and assets](08-identity.md) · [Native verification](../architecture/07-verification.md)

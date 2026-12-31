# Interaction

Compact, Expanded and inline details share one surface. A hidden host keeps the tray icon available. The native menu and inline actions cover preferences without a separate settings window.

## Hybrid behavior

Start in **Hybrid**. Reading a limit, moving the widget or switching periods leaves keyboard focus in the current application. Only explicit interaction can take focus.

| What the user does | What happens |
| --- | --- |
| Works in an ordinary application | Compact stays above ordinary windows. A maximized editor still counts as work. |
| Returns to a recognized desktop | Expanded appears at ordinary window level, without taking focus. |
| Clicks Compact or opens WinPrompt from the tray | Expanded becomes interactive above ordinary windows for this visit. |
| Selects **Tray only** | The widget hides. Opening from the tray gives one interactive visit. |
| Enables **Quiet mode** | Automatic display pauses in either mode. Explicit opening still works. |

Use Windows foreground, display and session events. Never poll for focus or cursor position. Ignore WinPrompt's own menus and focus changes when deciding whether the desktop is active. Hold the current form through a brief gap in foreground information. Prefer Compact if desktop recognition fails. Windows may hide the widget during Win+D. Respect that choice and allow recovery through the tray. See [Windows presentation policy](../architecture/03-windows.md).

## Open, inspect and return

Treat the entire capsule as one button. Hover shows a short tooltip with the current values and available reset times. Leaving dismisses it. Hover never expands, refreshes or takes focus. Clicking anywhere, including a metric or the diagonal arrows, opens the summary.

On Expanded, use the [component targets](03-components.md) consistently.

- **Account** opens Account details inline. The entire provider logo is one target. Show the reported plan in a separate row in details. Show a bucket selector under **Limits** when alternatives exist. A selection updates both forms and lasts while the verified account, workspace and bucket remain available.
- Click **the diagonal arrows**, an unused part of the summary or a read-only quota to collapse. A drag, a cancelled press or a release outside the shape never counts as a click. Inline details keep their own Back action. On a recognized desktop, keep Compact until the next external foreground context change or explicit open. In Tray only or Quiet mode, return to hidden.
- **Today**, **7 days** and **This month** select a saved reporting period. Update both local statistics, the tooltip and any visible Compact estimate immediately. Leave quota windows and reset times alone.
- **Tokens · This PC** and **API equivalent** open Usage details with focus on the corresponding section. Keep the selected period. Explain incomplete observations using the [data and copy rules](04-data-and-copy.md).

Opening details from an automatically expanded widget starts an interactive visit. Back restores the summary and focus to the invoking control. Activating another application ends the visit, closes details and restores the current automatic presentation. A browser sign-in can continue after focus leaves. Completion updates the account without bringing the widget forward.

## Move and place

Drag from anywhere on Compact or from the [clear space between Account and Collapse](02-layout.md#expanded-geometry) on Expanded. Wait for the Windows drag threshold before moving. Once crossed, suppress the click even if the pointer returns to its starting point. Releasing outside the original target without starting a drag cancels the click.

Keep the current form stable during a drag. Snap near work-area edges and save the monitor, nearest corner and offset only on release. Expand inward from the saved anchor. Adapt to display scaling and keep controls reachable after a monitor disconnects. **Lock position** prevents dragging while preserving clicks. **Reset position** moves the widget to the default anchor and leaves the lock preference unchanged.

## Tray and context menu

Primary tray activation opens the summary. Right-clicking the tray icon or either widget form opens the same native menu. Suspend automatic switching while it is open. Show checks for active preferences and offer only applicable account actions. Choosing a visibility preference ends the current visit.

| Group | Commands and behavior |
| --- | --- |
| Access | **Open WinPrompt** and **Refresh**. Refresh joins pending work and respects service retry limits. |
| Account | **Connect to Codex** or **Disconnect from Codex**. Offer **Sign in with ChatGPT** when required and **Cancel sign-in** while pending. Disconnect leaves Codex signed in. |
| Usage | **Enable local history** or **Disable and clear local history…**. Confirm cleanup before removing WinPrompt's local index and key. Preserve Codex files. |
| Recovery | Offer **Reload settings…** for conflicting or inaccessible settings, **Reset unreadable settings…** for damaged or newer data, **Retry saving settings** for an unchanged destination or **Retry cleanup** for unfinished removal. |
| Visibility | **Hybrid** and **Tray only** are mutually exclusive. **Quiet mode** is independent. |
| Compact | **Show API in Compact** adds the API estimate beside the limits. Off by default. Local history, the hover tooltip and Expanded stay independent of this choice. |
| Animations | **System** follows Windows and is the default. **On** enables widget motion even when Windows animations are off. **Off** makes changes immediate. |
| Transparency | **System** follows Windows by default. **On** uses [local highlights](01-foundations.md#glass-at-the-perimeter) when live glass is unavailable. **Off** uses opaque Black. |
| Widget scale | Choose **80%**, **90%**, **100%**, **110%** or **120%**. Select **100%** to restore the default size. |
| Placement | **Lock position** and **Reset position**. |
| Application | **Start with Windows** and **Exit WinPrompt**. Startup is off initially. Exit removes the tray icon. |

Open **Animations** or **Transparency** with the right arrow. Use the up and down arrows and Enter to select a mode. Each submenu checks its own choice even when high contrast suppresses both [motion](06-motion-and-accessibility.md#interruption-and-idle-behavior) and glass. Changes apply immediately to Compact, Expanded and inline details. They leave the widget size, position, Windows settings and other applications unchanged.

Open **Widget scale** with the right arrow and select a percentage with the arrow keys and Enter. Only the active size is checked. Compact, Expanded and inline details [resize in place](02-layout.md#widget-scale) and remember the choice after a successful save. Use the same submenu in the tray to restore **100%** if the widget is hidden or fails to draw. **Reset position** leaves the size unchanged.

Check **Start with Windows** only when Windows permits this installation’s exact command. If a write fails and the entry is unchanged, keep the current check mark and offer **Start with Windows (retry)**. **Recheck startup** reads the current state without making changes. It is the only startup action for a disabled, blocked, conflicting or unreadable entry. A change of command or Windows approval requires a new choice. **Retry saving settings** never changes startup.

Account connection and local history require separate user choices. Keep recovery commands usable through the tray if drawing fails. Report failed preference changes and incomplete cleanup. See [consent and retention](../architecture/06-storage.md).

## Review changed settings

When WinPrompt detects a settings conflict, stop both data sources. Compact shows **Sources off**. Expanded explains the conflict and offers one **Reload settings…** action, also available in details and the tray. Keep the current placement and visibility. Never open a confirmation in response to a file notification alone.

On request, show a modeless Windows confirmation with Cancel as the default. Disclose saved account access and whether history stays off, stays paused, resumes or has pending cleanup. Warn that unsaved changes will be lost. Label pending removal **Reload and clear** and explain that it removes the WinPrompt index and key while preserving Codex files. For an absent file offer **Use defaults**. A damaged or newer file requires separate confirmation before replacement.

Hide the underlying widget during confirmation and application. Dismiss an unconfirmed review on a new conflict, foreground change, navigation away or desktop suppression. Cancel leaves sources off. Returning to the widget restores an available focus target. The same confirmation works without the rendering device.

## Keyboard and interruptions

Clicking Compact or activating the tray icon opens Expanded with logical focus on Account. Keyboard activation shows its focus outline immediately once the header is actionable. A mouse click leaves the outline hidden under normal display settings. Automatic expansion takes no focus.

Tab follows Account, Collapse, any account action, the selected period, Tokens · This PC and API equivalent. Skip absent controls. Shift+Tab reverses direction. Arrow keys move and select within the period group. Enter or Space activates a button. Shift+F10 opens the native menu.

In Account details, focus Back first, then the selector if present and available actions in reading order. Escape closes one level at a time, starting with a menu or confirmation, then details, then the visit. Return focus to the opener when available. Follow [keyboard and accessibility guidance](06-motion-and-accessibility.md).

Session lock, disconnection, presentation mode or fullscreen on the widget monitor immediately hides the surface. Cancel the visit, dismiss menus and discard unfinished movement. Ignore open requests during suppression. On return, evaluate the current context without reopening a previous visit or stealing focus.

---

[Design overview](README.md) · [Next · Motion and accessibility](06-motion-and-accessibility.md)

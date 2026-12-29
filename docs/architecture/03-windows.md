# Window and composition

WinPrompt runs as a regular desktop application. A single widget window changes size, position and stacking order as the user switches between the desktop and other applications. The tray remains available independently of that window.

## Presentation policy

The reducer on the STA UI thread owns user preferences, temporary interaction state and the latest desktop observations. It uses a pure function in `src/app/presentation.rs` to derive `Presentation` (visibility, size mode, stacking order and activation policy). It also derives the `ViewModel` consumed by rendering and accessibility. Neither output contains Windows handles.

Apply the first matching rule.

| Condition | Presentation |
| --- | --- |
| Session locked or disconnected, presentation mode, or fullscreen on the widget monitor | Hide the widget and cancel temporary interaction. |
| User explicitly opened the widget from the tray or requested expansion | Show a temporary, interactive Expanded window above ordinary windows. |
| Tray-only preference or quiet mode | Hide the widget. |
| Hybrid mode with confirmed desktop foreground | Show Expanded at ordinary window level without activation. |
| Hybrid mode while working in an application | Show Compact above ordinary windows without activation. |

Escape or activation of another application ends temporary interaction. Recompute from current observations so dismissing a tray preview in tray-only mode hides the widget again. Suspend automatic changes between Compact and Expanded during a drag or menu interaction. Lock and fullscreen suppression still take priority. Never persist temporary expansion.

## Shell events and lifetime

`src/platform/` uses `windows-rs` to create two top-level windows. A hidden HWND receives tray callbacks, broadcasts and session changes. A message-only window would miss broadcasts. Worker completions use the separate event in the [runtime pump](02-runtime.md). The visible HWND is a borderless `WS_EX_TOOLWINDOW`, excluded from the taskbar and Alt+Tab.

Register the icon with `Shell_NotifyIcon` and set its callback version after every successful addition. On `TaskbarCreated`, restore the icon, refresh the desktop handle and resample the environment. Support both mouse and keyboard tray activation. Tray commands must remain available when the renderer fails. Include explicit open, refresh, connect or disconnect, sign-in when required, usage consent and cleanup, startup preference, mode, placement reset and exit. If tray registration fails, keep a reachable recovery window and retry on shell recovery. On shutdown unregister hooks and session notifications, remove the icon, release the visual tree and destroy both windows before closing the dispatcher queue.

Use an out-of-context [WinEvent hook](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook) for foreground changes. Track location changes only for the current external foreground window. Filter child events and coalesce callbacks into a pending UI message. Recheck the foreground window when handling it. Ignore WinPrompt's own activation when classifying the desktop. Also resample after unlock, resume, display changes and explicit tray commands. There is no foreground polling timer.

A non-null foreground handle matching [GetShellWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getshellwindow) is positive desktop evidence. Explorer can host the actual desktop view elsewhere. Also test resolving the [desktop shell view](https://devblogs.microsoft.com/oldnewthing/20130318-00/?p=4933) via `IShellWindows::FindWindowSW(SWC_DESKTOP)` and `QueryActiveShellView`. Compare its validated root HWND to the foreground window. Cache this observation for the current Explorer lifetime. Resolve it off the input path on a COM-initialized thread. Explorer folders and the taskbar share a process with the desktop, so process identity alone is insufficient.

Keep the last classification during a transient null foreground and prefer Compact when identification fails. Windows may minimize or obscure the widget during Win+D. Respect that action and allow explicit recovery from the tray. Avoid reparenting into Explorer or repeatedly raising the window.

Compare visible foreground frame bounds with the widget monitor's full bounds to detect borderless fullscreen. Exclude the desktop and cloaked windows. A maximized editor occupying only the work area should keep Compact visible. Treat [shell notification state](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ne-shellapi-query_user_notification_state) as a supplementary hint for presentations and exclusive fullscreen. Its quiet-time flag describes initial setup and upgrades. Quiet mode is a WinPrompt preference.

## Placement and input

Use a single layout pass per meaningful state change. Apply the target monitor and z-order before animating. During transitions keep input aligned with the visible controls or temporarily suppress actions on moving targets. A second transition supersedes the first. Ignore completion callbacks with obsolete transition IDs. Never animate a session lock or other immediate hide.

Enable per-monitor DPI awareness v2 before creating windows. Support dragging, optional position lock and edge snapping in device-independent pixels. Store a monitor identifier, the nearest corner and offsets in the same units. Resolve against the monitor work area, grow inward from the anchor and clamp after a mode change. Recalculate pixel bounds and hit regions together on `WM_DPICHANGED`. If a monitor disappears, move to a reachable work area and retain the saved preference until the user moves the widget.

Apply stacking changes with `SetWindowPos`, choosing `HWND_TOPMOST` or `HWND_NOTOPMOST` only when the policy changes. Use `SWP_NOACTIVATE` for automatic placement. Return `MA_NOACTIVATE` for passive mouse interaction. Permit keyboard focus on explicit open.

Use the same layout geometry for drawing, drag areas, interactive controls and UI Automation bounds. Expose a provider through `WM_GETOBJECT` with named values and actions. Route keyboard and accessibility commands through the same reducer events as pointer input. Announce meaningful state changes without repeatedly announcing countdowns. Respect high contrast, text scaling and reduced motion.

## Rendering and recovery

`src/render/` attaches a [Windows.UI.Composition desktop target](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/using-the-visual-layer-with-win32) to the widget HWND using the UI thread's `Windows.System.DispatcherQueue`. A D3D11 device with BGRA support backs Direct2D drawing surfaces. DirectWrite supplies text layout. Retain the visual tree and redraw affected surfaces when data, geometry or system preferences change. A hidden window accumulates invalidation until shown. Idle rendering needs no frame loop.

Schedule animation samples from the start of each transition at the widget monitor's nominal refresh rate. Skip missed samples and keep the end time. The message pump waits for input, worker completions and a one-shot frame timer together. If the high-resolution timer is unavailable, the ordinary message timeout covers the frame deadline. Cancel the timer when the wait ends.

For [Transparency](../design/05-interaction.md#tray-and-context-menu) **System** and **On**, respect Windows advanced effects, adapter and session capabilities, power policy and the window style. Only then request [DWM host backdrop support](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute) on the widget HWND. Whole-window system materials cover the full HWND. Use `CreateHostBackdropBrush` as the shared effect source and clip the resulting visual to the widget. Release the layer when hidden, in high contrast, on loss of support or when set to **Off**. Reevaluate on notifications without polling.

With a ready blur, Direct2D replaces the foreground tint within the selector, thumb and Collapse disc using [antialiased copy blending](https://learn.microsoft.com/en-us/windows/win32/api/d2d1_1/ne-d2d1_1-d2d1_primitive_blend). Restore source-over drawing immediately. During form fades, interpolate those tints toward black before drawing the foreground opacity layer.

While the blur is unavailable, **System** uses Black and **On** draws the [local glass treatment](../design/01-foundations.md#glass-at-the-perimeter) with source-over blending on an opaque black base. The controls fade with the foreground. Neither fallback needs a backdrop brush to draw. High contrast takes precedence over every mode. WinPrompt never reads desktop pixels.

Round the visible size once in physical pixels and keep the fractional corner radius. Center the perimeter stroke on the Composition clip so only the inner 1 DIP is visible. The clip owns outer antialiasing. Win32 uses a binary [region of scanlines](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-rgndata) covering every pixel with positive area inside that curve. Pointer capture and UI Automation follow the same rule. A pixel that only touches the curve belongs to the underlying window.

On device removal or target loss, release affected resources and rebuild from the latest view model. Repeated failure leaves the tray functional and defers retry to explicit open or a display change.

## Prototype boundary

Test desktop identification across Win+D, Explorer restart and mixed-DPI displays. Verify that clicks outside the visible shape reach a different process. Check both sides of the arc, including its joins with the straight edges. If exact input routing requires a [layered window](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#layered-windows), evaluate `UpdateLayeredWindow` with zero alpha outside the shape and no live backdrop. Record the tradeoff in the [verification plan](07-verification.md) before committing to that path.

---

[Architecture overview](README.md) · [Next · Codex](04-codex.md)

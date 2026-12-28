# Identity and assets

**Window Prompt** is the WinPrompt app icon. Four white panes suggest a desktop window. The dark gap between them forms a terminal `>`. The mark stays recognizable at a glance and works over either taskbar color.

## WinPrompt on Windows

| Resource | Purpose |
| --- | --- |
| [WinPrompt.png](../../resources/brand/winprompt/WinPrompt.png) | Selected 1254 × 1254 transparent PNG master for larger placements and the design preview heading. |
| [WinPrompt.ico](../../resources/windows/WinPrompt.ico) | Shell, shortcuts, window, notification area and preview favicon. Contains 16, 20, 24, 32, 40, 48, 64, 96, 128 and 256 px frames with alpha. |

Bundle the ICO as a native resource. For the tray, request the icon at the current small-icon size in physical pixels. Reuse the loaded handle while the size and visual state are unchanged. Keep the four panes legible. Use the tooltip for precise remaining percentages and reset times. See [tray behavior](03-components.md) and [Windows integration](../architecture/03-windows.md).

Set the app name as `WinPrompt` in Segoe UI Variable Text. The black tile contains the complete graphic. Avoid a second tile, glow, overlaid letters or any provider mark. The widget shows this app identity when disconnected and for API key sessions.

## Connected service

For a verified ChatGPT session, keep the service identity inside the widget. OpenAI owns the ChatGPT and Blossom marks. WinPrompt is an independent application. The two SVGs are unmodified files from the [official kits](../../resources/brand/chatgpt/README.md).

| Placement | File | Reference geometry |
| --- | --- | --- |
| Expanded Account button | [White ChatGPT logo](../../resources/brand/chatgpt/OAI_ChatGPT_Lockup_White.svg) | Scale the complete artwork to 36 DIP high and position at (20, 20). Its visible left edge aligns with the meter at x ≈ 26. |
| Compact | [White OpenAI Blossom](../../resources/brand/chatgpt/OAI_OpenAI-Blossom_White.svg) | Position the 48 DIP square file at (8, 6). The visible symbol is about 24 DIP across. |

Preserve the supplied proportions, lettering and clear space. Keep all reflections on the surrounding surface. Follow [OpenAI’s brand guidelines](https://openai.com/brand/) and confirm permitted use before distribution. If the logo cannot be used or loses contrast, use plain provider text in Expanded and omit the decorative mark in Compact. Keep the accessible provider name in both forms.

Keep the subscription separate from the logo. The Account tooltip can read `Account details · Plus`. Activating the button opens the `Plan` row. When the plan is unknown, omit both the suffix and the row. [Layout](02-layout.md) follows the actual limits in every case.

---

[Design overview](README.md) · [Review checklist](07-review.md)

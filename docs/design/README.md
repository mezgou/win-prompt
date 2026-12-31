# WinPrompt design

**WinPrompt uses one black surface.** The card should look quiet on a Windows 11 desktop and stay easy to read over a busy editor. Let the percentage, the reset time and the cost carry the visual weight. When Windows allows transparency, soft reflections pick out the edge. The center stays black.

[Open the interactive design preview](preview.html) · [See the glass edge on wallpaper](figures/black-glass.png) · [Read the architecture](../architecture/README.md)

![Black WinPrompt cards with two limits and one limit, each with its matching compact capsule](figures/overview.png)

The reference image shows **Show API in Compact** enabled. These are independent examples with synthetic values. The native widget shows one form at a time. The number of rows follows the windows Codex reports. Open Account details to see the sample plan. The plan name never selects a layout.

## What the user sees

| Context | Presentation | First question answered |
| --- | --- | --- |
| Working in an application | Compact, passive and above ordinary windows | How much allowance remains? |
| Returning to the desktop | Expanded, anchored at the same corner | When do the limits reset and how many tokens did I use here? |
| Opening the widget explicitly | Interactive Expanded view with inline details | Which allowance is this, which activity was counted and how complete is the estimate? |
| Tray only or quiet mode | Tray icon with an explicit open action | Can I check usage without keeping an overlay visible? |

## Review the reference

Open `preview.html` locally in a browser. Keep the repository layout intact so it can load the [local brand assets](08-identity.md). No installation, network access, credentials or Codex session are needed. The controls above the examples belong to the review page.

1. Start with **Standard**. Compare the single and double layouts at the same scale. The smaller card gives its one percentage more room.
2. Select **Wallpaper**. This changes the desktop behind both examples. The browser adds edge reflections automatically when it supports backdrop blur and reports no preference for reduced transparency.
3. Switch periods on one card. Local statistics update immediately. Check **Show API in Compact** to see the estimate in each capsule. The limit rows stay put. Select the ChatGPT logo for **Account details** or a statistic for **Usage details**.
4. Select **Low limits**, **Full limits**, **Partial pricing** or **Offline**. Check the result in both forms. Click the inward arrows or a quota to collapse the card. Open it again and use **Reset preview** to restore the side-by-side reference.

The preview illustrates dimensions, emphasis and representative states. The [native interaction contract](05-interaction.md) defines actual foreground behavior, tray, focus, consent and keyboard handling. The page cannot validate Windows composition, desktop detection, screen-reader support or energy cost. Its glass treatment illustrates the intended depth. Real edge refraction remains a native experiment.

## Design specification

| Document | Decisions |
| --- | --- |
| [01 · Visual foundations](01-foundations.md) | Black surface, glass edge, type scale, contrast and fallback |
| [02 · Layout and adaptation](02-layout.md) | Measured boxes, four standard sizes, positioning and overflow |
| [03 · Components](03-components.md) | Header, meters, period selector, statistics, tray, details and consent |
| [04 · Data and copy](04-data-and-copy.md) | English labels, plans, balances, reset times, partial and missing data |
| [05 · Interaction](05-interaction.md) | Hybrid state changes, temporary expansion, drag, keyboard and context menu |
| [06 · Motion and accessibility](06-motion-and-accessibility.md) | Transition timing, interruption, UI Automation and display settings |
| [07 · Review](07-review.md) | Reference states, material tests and native acceptance checks |
| [08 · Identity and assets](08-identity.md) | WinPrompt logo selection, [PNG master](../../resources/brand/winprompt/WinPrompt.png), [Windows icon](../../resources/windows/WinPrompt.ico) and provider artwork |

All measurements use DIP at default Windows text size. Widget plates are 2× captures. For disagreement between a picture and a rule, preserve data accuracy, accessibility, input behavior and [runtime policy](../architecture/02-runtime.md) first. Adjust the drawing to meet those requirements.

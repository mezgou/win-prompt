# Visual foundations

WinPrompt should stay legible in the corner of a busy editor. The first glance reads remaining allowance. The next finds reset times. The user can then inspect device usage and its estimated cost. Keep those three levels distinct in size and contrast.

Use a single **black surface** in both forms. Keep the center dark, the rim narrow and the progress fills restrained. This leaves the numbers visible even on the 60 DIP capsule.

The [Transparency submenu](05-interaction.md#tray-and-context-menu) controls glass at the perimeter, the period selector and the Collapse disc. **System** follows Windows by default. **On** keeps these highlights even without a live backdrop. **Off** uses opaque Black. All three modes share the same silhouette, geometry and hit targets.

## Color roles

Values below are sRGB design targets at rest. Apply alpha to an individual layer. Never fade the parent of a text or focus layer.

| Role | Opaque | With live glass | Use |
| --- | --- | --- | --- |
| `surface.base` | `#000000` | `#000000` over blurred backdrop | Primary body and opaque fallback |
| `surface.edge` | White at up to 12% over black | White at up to 16% | Two fading corner arcs, 1 DIP wide |
| `text.primary` | `#F7F8FB` | Same | Values and selected labels |
| `text.unit` | `#DCDEE5` | Same | Percent and approximation marks |
| `text.secondary` | `#B8BBC5` | Same | Reset times and captions |
| `line.divider` | White at 10% | Same | Decorative statistics separator |
| `meter.track` | `#262629` | Same | Recess behind the fill |
| `meter.normal` | `#E2E8F7` | Same | Silver fill, ring and tray arc |
| `meter.low` | `#FFCF89` | Same | 6–20% remaining |
| `meter.critical` | `#FF9B9B` | Same | 0–5% remaining |
| `meter.stale` | `#ADB1BD` | Same | Confirmed previous observation |
| `focus` | `#C5DCFF` | Same | Keyboard focus only |

Color is supplementary. Keep numerals white and retain the actual percentage at every threshold. Low and critical are cues for finite, current allowance only. A 5% balance means 5% remains. It does not imply the service has blocked use. Never apply these colors to dollars, token counts, unsupported values, stale estimates or unlimited credit. A monochrome rendering must still convey every value and state.

## Black, the baseline

1. **Elevation.** One broad shadow and one contact shadow follow the visible outline. Expanded starts with `#111727` at 28% opacity, offset 12 DIP down and blurred by 24 DIP. Add a 10% contact shadow at 2 DIP down with a 4 DIP blur. Reduce the broad shadow to 20%, 8 DIP down and 16 DIP blur on Compact. Shadows never enlarge the input region.
2. **Body.** Use solid black all the way across the reading area. No grey pools, grain, wallpaper tint or corner spotlight. Two short, faint arcs mark the silhouette on black. Leave the straight edges unpainted.
3. **Interactive layer.** Give the Collapse disc and the selected period a small highlight along their upper edge and a darker lower edge. Use a translucent, recessed selector base. Keep quota labels and totals optically flat.
4. **Foreground.** Only filled progress, the active control and keyboard focus receive local emphasis. Keep the white highlight at a progress endpoint narrow. Never outline individual statistics or repeat the perimeter treatment inside the card.

## Glass at the perimeter

Take two ideas from Apple's [materials guidance](https://developer.apple.com/design/human-interface-guidelines/materials) and [Liquid Glass presentation](https://developer.apple.com/videos/play/wwdc2025/219/). Controls can sit on a distinct optical layer and light can change as a shape moves. Here the user needs to read small text in front of an editor, so the treatment stays dark and concentrated at the perimeter.

![The widget on a colored desktop with black centers and brighter control edges](figures/black-glass.png)

| Layer | Expanded | Compact |
| --- | --- | --- |
| Background | One clipped backdrop with roughly 17 DIP of blur | Reduce to about 13 DIP |
| Black tint | About 99% across the center, 95% just inside the edges and 86–88% at the rim | 98% in the center, 95% by 12% of the height and 83–85% at the rim |
| Reflections | A short arc at upper left and a softer one at lower right | Keep both arcs on the curved ends even as the capsule width changes |
| Controls | One smoked selector with a brighter thumb and a matching Collapse disc | A clean edge around the whole capsule, no separate glass around each ring |

Fade each reflection to zero where the curve meets a straight edge. Let a little blurred wallpaper color pass through the perimeter. The middle must still read as black on white, colored and dark backgrounds. Never tint the text or let individual editor glyphs show through. When a control is pressed, compress the highlight into the edge. On release restore it during the normal interaction transition. During a resize, attach highlights to the changing outline so the silhouette feels continuous. No idle sweep or pointer-following light.

Within the controls, replace the black body tint locally. Let about 12% of the same blurred backdrop through the center of the track and 13–14% through the thumb and disc. Keep the two opposing reflections thin. A narrow inner shadow and a softer center give both raised controls depth on black. The thumb carries its reflections when the selection changes direction. Keep inactive segments free of outlines. Draw the keyboard cue separately.

**Native boundary.** One [Windows host backdrop](../architecture/03-windows.md) sits behind the foreground. Composition smooths the outer silhouette. The visible reflection stays 1 DIP inside it. The native controls and [browser preview](preview.html) simulate depth with tint, shadow and highlights. Neither bends the background image. See the [matched material samples](07-review.md#material-tests) for the distinction between synthetic pixels and live backdrop checks.

With **System** or **On**, use live glass only when Windows permits it and the clipped blur is ready. While the blur loads or is unavailable, **System** uses opaque Black. **On** draws the same curved reflections, inner shading, raised thumb and Collapse disc as translucent layers over solid black. This local treatment keeps the whole surface opaque. Wallpaper color cannot show through it, and it needs no desktop sampling.

High contrast keeps a continuous outline in system colors. Keyboard focus has its own outline in every mode. Recover the chosen treatment in place when conditions change. Keep [motion](06-motion-and-accessibility.md#interruption-and-idle-behavior) independent and preserve click accuracy and [idle power](../architecture/07-verification.md).

## Type and rhythm

Use [Segoe UI Variable](https://learn.microsoft.com/en-us/windows/apps/design/signature-experiences/typography) through DirectWrite with Segoe UI as fallback. Its open counters keep the small reset times readable and the narrow Display figures leave room for the label beside `100%`. Use **Display** for the percentages and footer amounts, **Small** for 12 DIP captions, resets and period labels, and **Text** for the remaining controls and copy. The preview names these optical families explicitly to avoid a silent fallback to static Segoe UI. Keep the [official ChatGPT artwork](08-identity.md) intact. Sizes and line heights are in device-independent pixels (DIP) at standard text scale. Keep digit widths tabular and use a shared baseline for each number and its unit.

| Role | Size / line height | Weight | Tracking |
| --- | --- | --- | --- |
| Two-window number | 52 / 60 | 550 | −0.03 em |
| Single-window number | 64 / 76 | 550 | −0.03 em |
| Percent sign, dual / single | 29 / 29 or 35 / 35 | 400 | −1 DIP |
| Connection name, text fallback | 16 / 22 | 600 | −0.4 DIP |
| Limit label | 15 / 20 | 600 | −0.25 DIP |
| Reset, footer label, period | 12 / 18 | 400–500 | Normal |
| Selected period | 12 / 18 | 650 | Normal |
| Footer value | 24 / 30 | 550 | −0.75 DIP |
| Approximation sign | 19 / 19 | 400 | Normal |
| Capsule value | 14 / 19 | 600 | Normal |
| Capsule caption | 12 / 16 | 400 | Normal |
| Details heading and body | 22 / 28 and 14 / 20 | 600 and 400 | Normal |

Preserve baseline alignment across different lengths such as `4%`, `74%` and `100%`. A smaller percent sign stays close to the digits. Use a single space between `≈` and the currency, keep the currency symbol with the amount and never split one estimate across lines.

## Shape and iconography

Use a 4 DIP spacing rhythm with 2 DIP adjustments for optical alignment. Expanded corners have a 36 DIP radius. Compact ends use half the measured height. Buttons are circles or short capsules. Standalone labels, limit rows and statistics share the parent surface without additional cards.

Use a 24 DIP provider mark and simple 16 DIP line symbols with rounded ends. The reset glyph is 12 DIP. Diagonal arrows point inward to collapse and outward to open. Use the [WinPrompt icon](08-identity.md) in the tray and window metadata. The official provider artwork identifies the connected service inside the widget.

---

[Design overview](README.md) · [Next · Layout](02-layout.md)

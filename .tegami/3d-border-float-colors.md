---
packages:
  takumi-core: minor
  takumi: patch
---

# 3D borders and outlines shade colours as Chrome does

`groove`, `ridge`, `inset` and `outset` borders and outlines now compute their light and dark edges from the colour's exact value, as Chrome does. Before, the colour was rounded to 8-bit sRGB first, so these cases painted different shades from Chrome:

- A colour outside sRGB, such as `color(display-p3 0.1 0.9 0.2)`, or one written in `lab()` or `oklch()`.
- A colour with fractional channels near the dark threshold, such as `rgb(32.4 32.4 32.4)`.
- A 1px `groove` or `ridge` outline around an inline element that wraps.

Translucent border sides also layer by their exact alpha.

#### Migration

`BorderProperties::color` holds `AbsoluteColor` values in place of `Color`. Convert an 8-bit colour with `.into()`.

```diff
- color: Sides([Color([255, 0, 0, 255]); 4]).into(),
+ color: Sides([AbsoluteColor::from(Color([255, 0, 0, 255])); 4]).into(),
```

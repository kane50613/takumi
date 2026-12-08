---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Color functions convert colors as Chromium does

`hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`, `color()`, relative colors, and `color-mix()` now convert through a port of Chromium's own color conversions, so colors that came out a level off now match Chromium. These functions also follow Chromium's parser:

- Hues wrap into 0 to 360 degrees.
- The comma-separated `rgb()` and `hsl()` reject `none`, `rgb()` rejects a mix of numbers and percentages, and `hsl()` requires percentages for saturation and lightness.
- `hsl()` and `hwb()` clamp negative percentages, and the comma-separated `hsl()` also clamps those above 100%. Relative colors keep them.

The `color` crate is no longer a dependency, which makes the WebAssembly build smaller.

#### Migration

`ColorInterpolationMethod` now returns takumi's own color space and hue types. `ResolvedGradientItem::replace_hints` still takes the resolved items and now returns stops whose colors are unpremultiplied sRGB as `[f32; 4]`, which `clamp_negative_offsets` takes.

```diff
-use color::{ColorSpaceTag, HueDirection};
+use takumi_core::style::{ColorSpace, HueDirection};

-if method.color_space() == ColorSpaceTag::LinearSrgb {
+if method.color_space() == ColorSpace::SrgbLinear {

-let [red, green, blue, alpha] = color.components;
+let [red, green, blue, alpha] = color;
```

---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-svg: patch
  takumi-pdf: patch
---

# CSS gradients paint each pixel as Chrome does

`linear-gradient()`, `radial-gradient()`, `conic-gradient()` and their repeating forms now shade every pixel with the port of Skia's gradient shader that SVG fills already use, as Chrome does. They used to read colors from a lookup table, so oblique, radial and conic gradients came out a step or two off from Chrome, and a hard stop could jump half a pixel. Gradients interpolated in `oklab`, `oklch`, `lab`, `lch`, `hsl`, `hwb` or another color space now convert each pixel back to sRGB the way Chrome does.

With the `dithering` option on, gradients now dither with the same 8x8 pattern as Chrome. Dithering stays off by default.

A length stop in an ellipse now measures along its horizontal radius, as in Chrome, so `radial-gradient(ellipse 10px 40px, red 5px, blue)` stays red until halfway out instead of an eighth of the way.

#### Migration

`takumi-core` no longer has the raster gradient tiles. `LinearGradientTile`, `RadialGradientTile`, `GradientOverlayTile`, and `LinearGradientFastPathKind` are gone, and `ConicGradientTile::new` and `ColorLut::new` no longer take a `dither` flag.

```diff
- ConicGradientTile::new(&gradient, width, height, &sizing, current_color, false);
+ ConicGradientTile::new(&gradient, width, height, &sizing, current_color);
```

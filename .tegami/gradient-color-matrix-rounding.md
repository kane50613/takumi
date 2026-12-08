---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Gradients, transformed images, and color-matrix filters match Chromium's pixels on x86 without AVX2 and in WebAssembly

Pixels that came out a level off in Chromium's x86 and WebAssembly builds now match them, and every platform gives the same output. This covers:

- Linear, radial, and conic gradients, and images drawn scaled or rotated.
- Conic gradients with a start angle, such as `conic-gradient(from 45deg, red, blue)`.
- Gradients interpolated with a polar hue, such as `in oklch longer hue`.
- `feColorMatrix` and the CSS filters built on it, such as `sepia()` and `hue-rotate()`.

Chromium on ARM and on x86 with AVX2 fuses each multiply-add, so a few of these pixels can still differ by a level from those builds.

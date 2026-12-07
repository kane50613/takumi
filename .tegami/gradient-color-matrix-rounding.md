---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Gradients, transformed images, and color-matrix filters match Chromium's pixels on x86

These now round as Skia's float raster pipeline does in Chromium's x86 and WebAssembly builds, so pixels that came out a level off there now match. Every platform gives the same output.

- Gradients and scaled or rotated images map each pixel into gradient or image space in Skia's order.
- Conic gradients with a start angle place their `t` as Skia does.
- Gradients interpolated with a polar hue, such as `in oklch longer hue`, turn their stop hues into degrees as Skia does.
- `feColorMatrix` and the CSS filters built on it, such as `sepia()` and `hue-rotate()`, sum their rows in Skia's order.

Chromium on ARM and on x86 with AVX2 fuses each multiply-add, so a few of these pixels can still differ by a level there.

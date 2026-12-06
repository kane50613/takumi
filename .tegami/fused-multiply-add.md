---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Gradients, blend modes, and filters round as Chromium on ARM does

Dithered and translucent gradients, blend modes, color-matrix filters, and `feTurbulence` now round each multiply-add once, as Chromium's float raster pipeline does on ARM and on x86 with AVX2, so pixels that used to come out a level off Chromium's match it. Every platform gives the same output. A gradient interpolated with a polar hue, such as `in oklch longer hue`, also turns its stop hues into degrees as Skia does.

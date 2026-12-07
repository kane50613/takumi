---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Gradients, blend modes, and filters evaluate multiply-adds in Skia's order

Dithered and translucent gradients, blend modes, color-matrix filters, and `feTurbulence` now evaluate each multiply-add in Skia's order, rounding the product before the add as Chromium's float raster pipeline does on x86 without AVX2 and in WebAssembly, so pixels that used to come out a level off Chromium's there match it. Every platform gives the same output. A gradient interpolated with a polar hue, such as `in oklch longer hue`, also turns its stop hues into degrees as Skia does.

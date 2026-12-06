---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Gradients under rounded corners blend as in Chromium

A gradient background on a box with `border-radius` now draws straight through the rounded corners, as Chromium does, instead of rounding its colors to 8 bits before the corners clip it. With `dithering` on, a translucent gradient under rounded corners now matches Chromium's pixels except along the curved edges. A rounded background with a color beneath its images, or with more than one image, blends its color and images together before the corners clip them once.

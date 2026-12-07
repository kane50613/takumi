---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Gradients under rounded corners blend as in Chromium

A gradient background on a box with `border-radius` now draws through the rounded corners as Chromium does, so a translucent gradient there, dithered or not, comes closer to Chromium's colors.

A `border-box` background under rounded corners also blends its color and images together before the corners clip them once, as Chromium does, when:

- the box has a border that paints, or
- the top image does not cover a color or another image beneath it.

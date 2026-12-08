---
packages:
  takumi-raster: patch
---

# Evenly spaced and duplicate gradient stops interpolate as in Chromium

A gradient whose stops sit a step apart, to within 1/4096, interpolates as evenly spaced stops, as Skia's gradient shader does, so stops written as `33.34%` and `66.67%` no longer leave pixels a level off Chromium's. A run of stops at one position keeps only its first and last, and a padded gradient with evenly spaced stops clamps its position to the gradient.

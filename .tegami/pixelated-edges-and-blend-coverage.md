---
packages:
  takumi-raster: patch
---

# Pixelated images pick Chromium's texel on pixel edges, and blend modes match it at antialiased edges

An image drawn with `image-rendering: pixelated` whose sample point falls exactly on the edge between two pixels now shows the pixel before the edge, as Chromium does. An image shifted by half a pixel at its own size now shows every source pixel once.

Shapes and layers drawn in a blend mode other than `normal` and `plus-lighter` now blend at full strength first and then fade by their edge coverage, so an antialiased edge can land a level closer to Chromium.

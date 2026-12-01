---
packages:
  takumi-raster: patch
---

# Bilinear image scaling rounds as Chrome does

An image drawn larger than its pixels, drawn under a transform at no more than twice its size, or drawn as a padded SVG `<image>`, now mixes neighbouring pixels with the rounding of Chrome's CPU rendering. Pixels between two source pixels can change by a level, and a point exactly halfway between black and white is now 128 where it was 127.

An image drawn at less than half its size still uses its box filter, and a repeated SVG `<image>` pattern its float sampler.

---
packages:
  takumi-raster: patch
---

# Scaled images blend neighbouring pixels as Chrome does

An image drawn larger or smaller than its pixels, a transformed image, and an SVG `<image>` now mix each pair of neighbouring pixels with the same rounding as Chrome's CPU rendering. Pixels between two source pixels can change by a level, and a point exactly halfway between black and white is now 128 where it was 127.

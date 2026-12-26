---
packages:
  takumi-raster: patch
---

# GIF frames keep their opaque pixels beside transparent ones

In an animated GIF, a frame with more than 256 colors and any transparent pixel now keeps one palette index for transparency. Before, some opaque pixels got the same index and showed as holes.

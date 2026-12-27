---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Repeated backgrounds and masks render faster

A repeating `background-image` or `mask-image` now draws only the tiles in view. The output is unchanged.

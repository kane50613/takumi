---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Repeated backgrounds and masks only draw the tiles in view

A `background-image` or `mask-image` that repeats over a box larger than the canvas drew every copy, including those outside the picture. Only the copies in view are drawn now, so such a render no longer slows down with the height of the box. The output is unchanged.

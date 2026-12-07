---
packages:
  takumi-core: patch
  takumi-raster: patch
---

# Transformed masks draw smoothly

A `mask-image` on a scaled or rotated element now draws the way its background images do, as in Chrome. The mask is sampled smoothly and its edges are anti-aliased, so gradients no longer step at each mask pixel and stripes and rounded corners no longer show jagged edges. Untransformed masks render exactly as before.

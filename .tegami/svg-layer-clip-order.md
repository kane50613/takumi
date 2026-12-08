---
packages:
  takumi-raster: patch
---

# SVG opacity layers fade before their clip

A clipped SVG group with `opacity` now scales by its opacity first and by the clip's coverage second, in the order Chrome draws it. The anti-aliased edge of such a group can change by one level per channel.

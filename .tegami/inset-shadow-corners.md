---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi-svg: patch
  takumi-pdf: patch
---

# Inset shadows follow `corner-shape`

An inset `box-shadow` on a box with `corner-shape: bevel`, `scoop` or another shape was cut with round corners. Its inner edge now has the shape of the box.

A mask that uses `mask-composite` or `mask-clip` no longer prepares its layers twice.

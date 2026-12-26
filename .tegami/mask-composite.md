---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
---

# Gradient borders made with `mask-composite` render

`mask-composite`, `-webkit-mask-composite`, `mask-clip`, and `mask-origin` now work, also inside the `mask` shorthand. Before, a gradient border drawn with two masks and `exclude` came out as a solid block.

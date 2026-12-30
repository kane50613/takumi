---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
  takumi: minor
  takumi-paint: minor
---

# A render that needs too much layout work returns an error

Each layout pass and each page may make 10,000 layout calls plus 4,096 for each box. A render that needs more now returns a layout error.

---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
  takumi: minor
---

# An `inline-flex` box inside a flex item keeps its height

A line that holds an `inline-flex` box with a flex child now sits on the baseline of that child's first line. In a flex item such a line was too tall. With 16px Geist it shrinks from 26px to 21px, the height it already has in a block. A table row with baseline-aligned cells can grow by 5px. PDF pages can break at other places.

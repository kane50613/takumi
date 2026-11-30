---
packages:
  takumi-raster: patch
---

# Nested clips round their edges as Chrome does

Where two clips overlap, such as `overflow: hidden` with rounded corners inside a `clip-path`, an anti-aliased edge pixel now takes the coverage Chrome gives it. It used to come out one step lighter in some pixels along the edge.

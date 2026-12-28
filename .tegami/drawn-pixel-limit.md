---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# A picture that draws too many pixels fails

A render now ends with the error "The picture draws too many pixels" when the layers, patterns and filters of an SVG, or the CSS filters of a page, draw more than about 2.1 billion pixels. Such a picture used to keep the render running.

A 1200 × 630 card can filter its whole surface about 2,800 times before it gets there.

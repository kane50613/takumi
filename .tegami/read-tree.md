---
packages:
  takumi-raster: minor
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Style each render's tree once

A render styled its tree to find the fonts and images it needs, then styled it again to draw it. It now draws the first tree when nothing changed in between, which takes about 10% off pages with a lot of CSS. In Rust, `RenderOptions::into_tree` gives the styled tree, and `render_tree` and `measure_tree` take one.

---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
  takumi: minor
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# `RenderNeeds` says whether another font file can follow

In Rust, the new `RenderNeeds::more_font_files` field says whether a pending lookup can reach another file, including one from a later font family.

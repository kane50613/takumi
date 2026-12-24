---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
---

# Images and SVGs draw COLRv1 fonts

The Noto Color Emoji on Google Fonts, and other COLRv1 fonts, now draw in color in images, SVGs, and `<text>` inside an SVG. They used to come out blank.

In PDFs, a COLRv1 glyph can now punch one layer out of another, and `text-shadow` follows its shape.

---
packages:
  takumi: patch
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# An SVG image draws with the font its `@font-face` rule loaded

An SVG image whose own `<style>` loads a font kept the picture of an earlier render when the same URL gave another font file later. The picture now depends on the files that `@font-face` rules read.

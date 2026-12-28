---
packages:
  takumi-core: patch
  takumi-pdf: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# Smaller lossless WebP files in WebAssembly

In the WebAssembly build, lossless WebP files of 205 rendered cards take 31% less space and decode to the same visible pixels. Encoding takes longer, about 5 ms more for an average card. Photos stay close to their previous size, and native WebP output is unchanged.

Some damaged WebP images now display the correct colors in WebAssembly and in PDFs.

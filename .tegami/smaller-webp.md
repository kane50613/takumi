---
packages:
  takumi-core: patch
  takumi-pdf: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# Smaller lossless WebP files in WebAssembly

In the WebAssembly build, our test images and animations took up 52% less space as WebP files and decoded to the same visible pixels. Photos stayed close to their previous size, and native WebP output is unchanged. Some damaged lossy WebP images now display the correct colors in WebAssembly and in PDFs.

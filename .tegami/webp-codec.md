---
packages:
  takumi-core: patch
  takumi-pdf: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# The WebAssembly module is about 130 KB smaller

`@takumi-rs/wasm` and `takumi-pdf` now read WebP images with a decoder of Takumi's own, and `@takumi-rs/wasm` writes lossless WebP files with its own encoder. The files it writes stay byte for byte the same.

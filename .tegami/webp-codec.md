---
packages:
  takumi-core: patch
  takumi-pdf: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# Smaller WebAssembly download with WebP support

The raster WebAssembly module is about 130 KB smaller. WebAssembly and PDF decode WebP images with the same colors as the native renderer. Lossless WebP output in WebAssembly stays byte for byte the same.

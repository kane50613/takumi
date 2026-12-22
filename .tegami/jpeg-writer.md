---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Download 5 KB less WebAssembly

Takumi now writes JPEG images with its own encoder, which gives the same files as before. The WebAssembly files in `@takumi-rs/wasm` take about 5 KB less with Brotli, and they encode a JPEG about 10% faster.

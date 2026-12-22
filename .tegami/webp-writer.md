---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# WebAssembly writes WebP images faster and downloads 8 KB less

`@takumi-rs/wasm` now writes lossless WebP images with Takumi's own encoder, which gives the same files. A card of text encodes in under half the time, and the WebAssembly files take about 8 KB less with Brotli.

`WebPError::EncodeFailed` is gone from the Rust API, since nothing returned it.

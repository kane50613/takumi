---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Non-sRGB gradients and linear color filters render faster

Color transfer stages now process chunks with inline rounding instead of per-channel `floorf` and `rintf` calls, allowing SIMD vectorization on native and WebAssembly builds while producing byte-for-byte identical pixels and a smaller binary.

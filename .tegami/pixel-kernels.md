---
packages:
  takumi-raster: patch
  takumi-core: patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/core": patch
---

# Speed up PNG filtering, resampling, blurs and gradients in WebAssembly

Takumi reuses rows when rendering shadows and skips filter trials on repeated PNG rows. RGBA premultiplication also runs faster on WebAssembly, aarch64 and x86_64. The pixels and PNG filter choices stay the same.

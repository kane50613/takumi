---
packages:
  takumi-raster: patch
  takumi-core: patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/core": patch
---

# Speed up PNG filtering, image resampling and gradients in WebAssembly

Takumi also premultiplies RGBA images faster on WebAssembly, aarch64, and x86_64. The output pixels and PNG filter choices stay the same.

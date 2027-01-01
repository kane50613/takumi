---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-paint: patch
---

# Cards with matching shadows render faster

Takumi reuses blurred shadow masks when cards have the same coverage, blur and crop. Shadows with different dimensions skip the shared mask pool.

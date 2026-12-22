---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Draw gradients, shadows and resized images faster

Takumi now draws gradients, shadows, rounded corners and images that change size with less work per pixel, and every pixel stays the same. An Open Graph card with a gradient renders about 35% faster in WebAssembly and 20% faster in the native binding, before it is encoded.

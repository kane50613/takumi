---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-paint: patch
---

# Animations with a static gradient render faster

Rust's `render_animation` reuses an opaque gradient that covers the frame while other elements move. Streaming encoders keep their existing memory use.

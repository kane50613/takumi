---
packages:
  takumi: patch
  takumi-core: patch
  takumi-pdf: patch
  takumi-paint: patch
  takumi-raster: patch
  takumi-svg: patch
  takumi-cli: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/cli": patch
---

# Animated text strokes stop at zero width

When an easing curve overshoots, Takumi now clamps negative `-webkit-text-stroke-width` values to `0px`.

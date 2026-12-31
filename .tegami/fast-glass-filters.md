---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-paint: patch
---

# Frosted glass and backdrop filters render faster

`filter: blur()` and `backdrop-filter` chains now run faster on both single-threaded and multi-threaded native renders. Upright elements produce byte-identical pixels, while a rotated `backdrop-filter` element samples what is behind it with a difference of at most 1 per channel.

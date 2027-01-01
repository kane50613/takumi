---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Repeated templates export to PNG faster

Large, detailed PNGs can render faster when a template changes text over the same photo or gradient. In a Node WASM dashboard benchmark, each render went from about 12.3 ms to 8.0 ms. Keep the same renderer alive across calls so it can reuse parts of the compressed PNG.

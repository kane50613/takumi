---
packages:
  takumi-raster: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Draw linear gradients at an angle faster

A linear gradient that is not horizontal took several times as long to draw in 2.23 as in 2.22. It now takes about a quarter of its 2.23 time in WebAssembly and at most half of it in native builds. In WebAssembly, radial and conic gradients also draw in about half the time. Pixels are unchanged.

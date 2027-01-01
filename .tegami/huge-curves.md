---
packages:
  takumi-raster: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Curves with huge coordinates stay inside their shape

A quadratic curve with coordinates in the hundreds of millions could paint pixels outside its own bounds.

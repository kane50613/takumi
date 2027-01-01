---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/wasm": patch
---

# The first image on a cold Worker takes 11% less CPU

The engine has less code to compile before it can draw. The first 1200×630 card in `workerd` went from 87 ms to 77 ms of CPU.

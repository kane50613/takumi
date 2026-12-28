---
packages:
  takumi-raster: patch
---

# JPEG output is written up to ten times faster

A JPEG card of 1200×630 now encodes in 1 to 6 ms in the WASM build, where it took 9 to 11 ms, and in 1 to 3 ms in the native build, where it took 6 to 8 ms. The images look the same, and the files are as large as before.

---
packages:
  takumi-raster: patch
  "@takumi-rs/core": patch
---

# Draw non-horizontal linear gradients faster in native builds

In native builds, a linear gradient at an angle now renders in about half the time it took in 2.23, though it is still slower than in 2.22. Pixels are unchanged, and WebAssembly render times stay as they were.

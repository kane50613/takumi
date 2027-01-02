---
packages:
  takumi-raster: patch
  takumi: patch
  takumi-cli: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/cli": patch
---

# Large and repeating backgrounds draw only what is visible

Pages with large gradient or blended backgrounds, or with tiny repeating tiles, render faster and use less memory. One wide page went from 8.6 s and 816 MB to 0.44 s and 56 MB. Pixels stay the same.

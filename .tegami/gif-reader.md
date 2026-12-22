---
packages:
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# GIF images draw faster and the WebAssembly download is 5 KB smaller

Takumi now reads GIF images with its own decoder. Drawing one takes 25% to 45% less time in WebAssembly, and the files in `@takumi-rs/wasm` take about 5 KB less with Brotli.

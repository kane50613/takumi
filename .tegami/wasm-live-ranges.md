---
packages:
  "@takumi-rs/wasm": patch
---

# Shrink the WebAssembly download by reusing locals

The WebAssembly files in `@takumi-rs/wasm` compress better, so the download is about 24 KB smaller with Brotli. The rendered output is the same.

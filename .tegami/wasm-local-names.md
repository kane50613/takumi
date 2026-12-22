---
packages:
  "@takumi-rs/wasm": patch
---

# Shrink the WebAssembly download again

The WebAssembly files in `@takumi-rs/wasm` compress better, so the download is about 27 KB smaller with Brotli. The rendered output is the same.

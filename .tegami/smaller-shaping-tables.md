---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Smaller text shaping in WebAssembly

`@takumi-rs/wasm` is 18 KB smaller with Brotli, and `takumi-pdf` uses the same smaller tables. Text comes out the same.

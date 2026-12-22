---
packages:
  "@takumi-rs/wasm": patch
---

# Download 2 KB less WebAssembly

The WebAssembly files in `@takumi-rs/wasm` name the functions they share in an order that compresses better, and take about 2 KB less with Brotli.

---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# The WebAssembly downloads are smaller

Font code that takumi never runs is left out of `@takumi-rs/wasm` and `takumi-pdf`.

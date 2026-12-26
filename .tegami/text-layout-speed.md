---
packages:
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Lay out text faster

Pages with a lot of text render faster in WebAssembly, most of all those with `text-align: justify` or `text-transform: capitalize`. The output is unchanged.

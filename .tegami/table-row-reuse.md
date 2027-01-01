---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Long tables render faster

Rows with the same styles and structure share their layout work, and equal text in a column is measured once. A PDF of a 2,000-row table takes about 6% less time on native and 8% less in WebAssembly.

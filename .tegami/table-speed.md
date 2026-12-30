---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Long tables render in about half the time

A PDF of a table with 2,150 rows renders in 158 ms in WebAssembly, down from 298 ms, and its file is 11% smaller. In Node.js and Bun, where `takumi-pdf` now uses the native binding, it takes 67 ms. The same table with inline styles, drawn as an image, takes 110 ms instead of 214 ms.

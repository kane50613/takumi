---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Column flex layout includes table captions

In a column flexbox, a table with `flex: 0 0 90px` and a 10px caption takes 100px in the main axis. The caption no longer takes space away from the grid.

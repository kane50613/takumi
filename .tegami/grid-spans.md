---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Grid items that span many fixed rows or columns are placed faster

A grid with thousands of items at fixed rows or columns now takes much less time to place them.

An item that no longer fits before column 10,000,000 now starts at the first free column and ends at the last one, where it used to move to the last column in some grids.

---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Table cells that span thousands of rows take less work

Table layout no longer adds up the rows again for each cell that spans them.

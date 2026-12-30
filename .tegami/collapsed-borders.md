---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Large tables with collapsed borders take less memory

A large table with `border-collapse: collapse` now stores only the parts of its border grid that it uses.

---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Very large `line-height` values stay finite

A `line-height` that works out too large is now held at the largest finite number, and one that is not a number becomes 0.

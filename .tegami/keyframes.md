---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Many elements with the same animation render faster

Elements that share an `@keyframes` rule now also share its merged keyframes.

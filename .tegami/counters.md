---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Many CSS counters take less time and memory

Elements that change the same counters now share one list of the changes.

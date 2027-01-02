---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
  takumi-paint: patch
  takumi-cli: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  "@takumi-rs/cli": patch
---

# Large transparent WebP images take less memory

A lossy WebP with transparency is now decoded and scaled row by row. A page with a large one went from 406 ms and 172 MB to 227 ms and 46 MB. Pixels stay the same.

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

A lossy WebP with transparency is now decoded and scaled row by row when its alpha stream has no color cache or predictor transforms. A page with a large one went from 385 ms and 417 MB to 248 ms and 104 MB. Pixels stay the same.

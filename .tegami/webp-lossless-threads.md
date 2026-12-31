---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Lossless WebP files are smaller and encode on several threads

Our templates encode about 1.4 times as fast on four threads, and the files are 5% smaller. The pixels are the same, but the bytes differ from earlier versions, so update any stored checksums.

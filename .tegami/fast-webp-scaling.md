---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Scaled WebP photos render faster and use less memory

Scaling large WebP images down to card size is faster on both native and WebAssembly with byte-for-byte identical output. On a 2400x1600 photo scaled to 1200x800, a full native render drops from 38 ms to 26 ms for lossy WebP and from 42 ms to 18 ms for lossless WebP, while peak memory for lossless WebP drops by 4.5 MB. In WebAssembly, the same render drops from 53 ms to 37 ms for lossy WebP and from 63 ms to 31 ms for lossless WebP.

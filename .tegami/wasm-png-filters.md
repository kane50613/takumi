---
packages:
  takumi-core: patch
  "@takumi-rs/wasm": patch
---

# Encode photo PNGs faster in WebAssembly

A PNG with many colors, such as a photo, spends most of its time filtering rows. That part now runs 16 bytes at a time in WebAssembly, so a 1200×630 photo takes about a quarter less time. The bytes written are the same.

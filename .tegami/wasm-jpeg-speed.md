---
packages:
  "@takumi-rs/wasm": patch
---

# WebAssembly encodes JPEG faster

A 1200×630 photo at quality 75 now takes about a third less time to render to JPEG in WebAssembly. The output is byte-identical.

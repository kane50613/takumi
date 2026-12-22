---
packages:
  "@takumi-rs/wasm": patch
---

# Compress large images in parallel

Wasm renders can finish sooner when the host provides streaming zlib. A single input of at least 640 KiB can use up to eight compressors. The encoded bytes may change. Decoded pixels stay the same.

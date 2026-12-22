---
packages:
  "@takumi-rs/wasm": patch
---

# Shrink the WebAssembly download by normalizing text on the host

`@takumi-rs/wasm` now asks JavaScript how accented characters compose and decompose instead of carrying its own table. The download is about 4 KB smaller with Brotli. The rendered output is the same.

---
packages:
  "@takumi-rs/wasm": patch
---

# Return pairs without going through memory

Functions in `@takumi-rs/wasm` that return two values now hand both back directly instead of writing them to memory, so the download is about 23 KB smaller with Brotli. The rendered output is the same.

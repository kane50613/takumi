---
packages:
  "@takumi-rs/wasm": patch
---

# Share layout arithmetic between callers

`@takumi-rs/wasm` now keeps one copy of the saturating addition and subtraction that layout uses, so the download is about 6 KB smaller with Brotli. The rendered output is the same.

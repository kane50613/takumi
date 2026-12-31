---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Lossless WebP encoding is faster

Encoding lossless WebP images now avoids extra pixel copies and uses parallel passes when rayon is enabled, producing identical output bytes.

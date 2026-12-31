---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/wasm": patch
---

# Lossless WebP files from WebAssembly are much smaller

WebAssembly now uses hash-chain matching for lossless WebP instead of encoding only horizontal runs. A 1200x630 docs card drops from 189,988 bytes to 74,630 bytes, and nine public card templates together drop from 370,872 bytes to 207,298 bytes (-44%). Decoded pixels are unchanged, and native output bytes are unchanged.

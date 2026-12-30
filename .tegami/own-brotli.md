---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Smaller WOFF2 reading in WebAssembly

After Brotli compression, `@takumi-rs/wasm` is about 9 KB smaller and the WebAssembly file of `takumi-pdf` about 12 KB. Small WOFF2 fonts take up to 0.04 ms longer to register.

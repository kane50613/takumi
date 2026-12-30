---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Smaller WOFF2 reading in WebAssembly

After Brotli compression, `@takumi-rs/wasm` is about 11 KB smaller and the WebAssembly file of `takumi-pdf` about 13 KB. Loading a WOFF2 font also takes less memory: Noto Sans TC needs 22 MB instead of 26 MB. Small fonts take up to 0.03 ms longer to register.

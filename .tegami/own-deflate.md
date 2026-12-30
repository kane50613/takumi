---
packages:
  "@takumi-rs/wasm": patch
  "@takumi-rs/core": patch
  takumi-pdf: patch
  takumi-core: patch
---

# Faster PNG output and a smaller WebAssembly file

Images with flat colors encode to PNG faster, at about the same file size. After Brotli compression, `@takumi-rs/wasm` and the WebAssembly file of `takumi-pdf` are each about 14 KB smaller.

In `takumi-core`, `PngEncoding::encode` returns `Vec<u8>` instead of `io::Result<Vec<u8>>`.

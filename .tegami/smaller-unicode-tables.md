---
packages:
  takumi-core: patch
  takumi-pdf: patch
  "@takumi-rs/wasm": patch
---

# The WebAssembly downloads are smaller

The image module is 4.4 KB smaller after gzip and the PDF module 2.4 KB smaller. Renders take the same time and look the same. Warnings now print invisible Unicode characters as they are.

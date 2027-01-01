---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Smaller WebAssembly downloads

With gzip, the image module is 4.8 KB smaller and the PDF module is 6.5 KB smaller. With Brotli, they are 3.3 KB and 4.6 KB smaller. The uncompressed files grow by about 18 KB each.

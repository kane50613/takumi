---
packages:
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Smaller WebAssembly downloads

Browsers download fewer bytes for `@takumi-rs/wasm`, `takumi-pdf`, and `takumi-paint` when the server uses Brotli or gzip. Rendered output stays the same.

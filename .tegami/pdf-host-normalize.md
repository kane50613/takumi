---
packages:
  "takumi-pdf": patch
---

# Smaller PDF WebAssembly file

`takumi-pdf` is 9 KB smaller with Brotli. It decomposes characters with `String.prototype.normalize` instead of tables of its own.

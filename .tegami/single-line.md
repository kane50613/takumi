---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Tables with short text in each cell render faster

Large tables take less time to render when the text in each cell fits on one line. Column widths still account for every row.

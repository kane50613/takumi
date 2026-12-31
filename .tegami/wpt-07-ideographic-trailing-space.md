---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Full-width spaces can hang at a soft line break

In a narrow block with `white-space: pre-wrap`, a full-width space in `ああ　ああ` can hang past the first line's edge. It stays visible without pushing the preceding characters onto a different line.

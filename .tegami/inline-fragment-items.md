---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Read text from each inline fragment

Custom rendering backends should call `TextFragment::text()` for the text of a run, including generated ellipses and hyphens. The byte ranges from `clusters()` are relative to that string.

This removes `TextItem::text_range`, `FragmentItems::text()`, and `PaintedInline::text()`. The stable API in `takumi::prelude` is unchanged.

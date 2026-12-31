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

A custom rendering backend reads the text of a run from `TextFragment::text()`, including generated ellipses and hyphens. The byte ranges from `clusters()` are relative to that string instead of the whole paragraph. The stable API in `takumi::prelude` is unchanged.

#### Migration

`TextItem::text_range`, `FragmentItems::text()`, and `PaintedInline::text()` are gone.

```diff
-let text = &items.text()[run.text_range.clone()];
+let text = run.text();
```

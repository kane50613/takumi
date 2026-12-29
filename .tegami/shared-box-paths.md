---
packages:
  takumi-core: minor
  takumi-pdf: patch
  takumi: patch
---

# Long tables lay out with fewer allocations

A box and its text no longer copy the path, the glyph lists and the text they already hold. Pages stay the same.

In `takumi-core`, `NodePaint::path` is an `Rc<[usize]>`, and `ProcessedInlineSpan::Text` has a `byte_range` instead of its own `text`.

#### Migration

```diff
- let ProcessedInlineSpan::Text { text, .. } = span;
+ let ProcessedInlineSpan::Text { byte_range, .. } = span;
+ let text = &fragments.text()[byte_range.clone()];
```

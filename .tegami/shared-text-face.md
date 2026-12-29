---
packages:
  takumi-core: minor
  takumi-pdf: patch
  takumi: patch
---

# Documents with many short texts render faster

Texts that share a font, size and color now share one `TextFace` instead of each keeping a copy. A PDF of a 2,150-row table renders in about 5% less time.

In `takumi-core`, a `ShapedRun` holds its `TextFace` in `face`. Its fields still read as the run's own. `ResolvedGlyphs` is now a type with a `get` method instead of a hash map.

#### Migration

```diff
- run.resolved_glyphs.contains_key(&glyph.id)
+ run.resolved_glyphs.get(&glyph.id).is_some()
```

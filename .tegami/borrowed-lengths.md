---
packages:
  takumi-core: minor
---

# Lend lengths and page sizes instead of copying them

`Size::as_length` and `MaxSize::as_length` return `Option<&Length>`. `SpacePair::used_px` and `BackgroundPosition::resolve` take `&self`.

`PagedLayout::into_results` returns the page sizes with the results.

#### Migration

```diff
-let sizes = layout.sizes().clone();
-let results = layout.into_results();
+let (results, sizes) = layout.into_results();
```

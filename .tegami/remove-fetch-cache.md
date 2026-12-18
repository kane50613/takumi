---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# `images.fetchCache` is removed

A render without its own `fetch` keeps its downloads in a store that the renders of one package share, so a `Map` passed as `fetchCache` is no longer needed. Each binding bundles its own store, so an image and a PDF render can download the same URL once each, and two renders that miss the same URL at once both download it. The `ImageFetchCache` type is gone too.

#### Migration

```diff
- const fetchCache = new Map<string, Promise<ArrayBuffer>>();
-
- await render(<Card />, { images: { fetchCache } });
+ await render(<Card />);
```

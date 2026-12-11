---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  "@takumi-rs/helpers": major
  takumi-pdf: major
  takumi-paint: major
---

# `images.fetchCache` is removed

A render without its own `fetch` keeps its downloads in a store every renderer in the process shares, so a `Map` passed as `fetchCache` is no longer needed. The `ImageFetchCache` type is gone too.

#### Migration

```diff
- const fetchCache = new Map<string, Promise<ArrayBuffer>>();
-
- await render(<Card />, { images: { fetchCache } });
+ await render(<Card />);
```

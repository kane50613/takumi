---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-core: minor
  takumi: minor
---

# `cache.clear` drops what a cache holds

`cache.clear(kind)` drops what the shared renderer's cache holds of `"images"`, `"glyphs"`, or `"styles"`, and `cache.clear()` drops all of them. Font files stay, since the renderer tracks the ones it holds. A renderer's `clearCache(kind)` does the same for its own cache, and `Cache::clear` for a Rust one.

```ts
import { cache } from "takumi-js";

cache.clear("images");
```

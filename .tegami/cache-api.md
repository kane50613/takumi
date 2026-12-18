---
packages:
  takumi-js: major
---

# `cache` sets and reads the shared renderer's cache, and `cacheStats` is removed

`cache.configure(options)` sets the cache of the renderer that `render` and the other functions share, which only a renderer you created could set before. `cache.stats()` replaces `cacheStats()` and reports zeros before the first render instead of `undefined`.

#### Migration

```diff
- import { cacheStats } from "takumi-js";
+ import { cache } from "takumi-js";

- const memory = cacheStats()?.memory.current ?? 0;
+ const memory = cache.stats().memory.current;
```

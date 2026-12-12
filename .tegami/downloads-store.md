---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# `cache` covers the download store

`cache.configure({ downloads: { maxBytes } })` sizes the store that downloaded fonts, images, and style sheets go through, `cache.stats().downloads` reports what it holds, and `cache.clear("downloads")` empties it. `cache.clear()` empties it too.

```ts
import { cache } from "takumi-js";

cache.configure({ downloads: { maxBytes: 8 * 1024 * 1024 } });
cache.stats().downloads;
cache.clear("downloads");
```

The store now holds 16 MiB by default with WebAssembly, down from 32 MiB, since a Cloudflare Worker has 128 MiB for everything. Every package and `fetch` function in a process shares the one store, where each copy of takumi's bindings used to keep its own for each `fetch` function.

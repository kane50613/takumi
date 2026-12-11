---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  "@takumi-rs/helpers": major
  takumi-pdf: major
  takumi-paint: major
---

# `cache` is the only way to size a renderer's memory

`RendererOptions` no longer takes `cacheMaxBytes` or `fontCacheMaxBytes`, and the `FontCacheOptions` type is gone. `takumi-js` and `@takumi-rs/core` no longer export `setGlyphCacheMaxBytes`.

#### Migration

```diff
- new Renderer({ cacheMaxBytes: 64 * 1024 * 1024, fontCacheMaxBytes: 0 });
+ new Renderer({ cache: { maxBytes: 64 * 1024 * 1024, fonts: "none" } });

- setGlyphCacheMaxBytes(0);
+ new Renderer({ cache: { glyphs: "none" } }); // Renderer from takumi-js/node
```

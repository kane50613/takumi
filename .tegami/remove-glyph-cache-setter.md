---
packages:
  takumi-core: major
  takumi: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-js: major
---

# `setGlyphCacheMaxBytes` is removed

`setGlyphCacheMaxBytes` is gone from `takumi-js`, `@takumi-rs/core`, and `@takumi-rs/wasm`, and `set_glyph_cache_max_bytes` is gone from takumi-core. A cache keeps glyphs unless its own options say otherwise.

#### Migration

```diff
- setGlyphCacheMaxBytes(0);
- const renderer = new Renderer();
+ const renderer = new Renderer({ cache: { glyphs: "none" } });
```

```diff
- set_glyph_cache_max_bytes(0);
- let cache = Cache::default();
+ let cache = CacheOptions::builder().glyphs(ImageCacheMode::None).build();
```

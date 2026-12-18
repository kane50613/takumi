---
packages:
  takumi-core: major
  takumi: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# Rename `ImageCacheMode` to `CacheMode`

The mode that `CacheOptions` takes for images, glyphs, and fonts is now `CacheMode`, in `takumi_core::resources::cache`, in Rust and in the TypeScript types of `@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, and `takumi-paint`, as `takumi-js` already calls it. `ImageCacheMode` is removed from both.

#### Migration

```diff
- use takumi::prelude::ImageCacheMode;
+ use takumi::prelude::CacheMode;

- let cache = CacheOptions::builder().images(ImageCacheMode::None).build();
+ let cache = CacheOptions::builder().images(CacheMode::None).build();
```

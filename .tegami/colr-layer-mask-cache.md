---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# Repeated COLR emoji render faster, and their edges can shift slightly

Text drawn from a COLR color font, such as Twemoji's, can show antialiased edges a few levels different from before, because each layer now sits at the same quarter-pixel positions as a plain glyph. Each layer's mask is also cached for its size and subpixel position, so a repeated emoji renders faster.

#### Migration

In Rust, `ResolvedColorLayer` has a new `cache_signature` field, the hash of its `paths` that keys the layer's mask. A struct literal sets it from the paths:

```diff
  ResolvedColorLayer {
+   cache_signature: PathCommand::digest(&paths),
    paths,
    palette_index,
    alpha,
  }
```

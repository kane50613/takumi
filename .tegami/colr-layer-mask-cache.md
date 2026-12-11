---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# Repeated COLR emoji render faster, and their edges can shift slightly

Text drawn from a COLR color font, such as Twemoji's, now rasterizes each emoji's layers once per size and reuses them. The layers sit at the same quarter-pixel positions as plain glyphs, so their antialiased edges can differ from before by a few levels.

In Rust, `ResolvedColorLayer` has a new `cache_signature` field, the hash of its `paths`.

---
packages:
  takumi-core: patch
  takumi-raster: patch
  "@takumi-rs/core": patch
---

# Photos take less time to save as lossless WebP

Native builds skip redundant searches when encoding photos. Cards with repeated patterns can also produce smaller files. The encoded bytes change, but the decoded pixels stay the same.

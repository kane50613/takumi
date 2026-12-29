---
packages:
  takumi-core: patch
  takumi-pdf: patch
  "@takumi-rs/core": patch
---

# WebP images in native PDFs decode faster

PDFs made with `@takumi-rs/core` now read WebP images with libwebp, as image renders do. The files do not change, and the native binary no longer holds a second WebP decoder.

---
packages:
  takumi-core: minor
  takumi-pdf: patch
---

# PDF reuses a bitmap's deflated streams across renders

A PDF that embeds the same decoded bitmap as an earlier render sharing its `Cache` now reuses the deflated color and alpha streams instead of splitting and deflating the image again. A document that repeats a photo renders about 85% faster from the second render on.

`Cache::encoded_image` keeps what a backend encodes from an image, keyed by the encoding's type, `ImageBuffer::content_hash`, and a variant for anything else the encoding depends on.

---
packages:
  takumi-core: patch
  "@takumi-rs/helpers": patch
---

# Spaces around a link or image URL are ignored

`<a href=" https://example.com">` now becomes a link in a PDF, and an `<img>` whose `src` starts or ends with a space or line break is now fetched. Browsers ignore this whitespace too. An image you pass in `images` still matches when its `src` carries the same whitespace.

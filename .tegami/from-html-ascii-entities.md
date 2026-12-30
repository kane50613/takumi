---
packages:
  "@takumi-rs/helpers": patch
  takumi-js: patch
---

# `fromHtml` decodes every HTML name for an ASCII character

`fromHtml` and `fromJsx` kept names such as `&sol;`, `&period;` and `&colon;` as written, so an image `src` with one asked for a different path than the same markup passed to a `Renderer`. They now decode them.

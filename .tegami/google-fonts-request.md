---
packages:
  "@takumi-rs/helpers": patch
  takumi-js: patch
---

# `googleFonts` drops repeats and limits the request URL

`googleFonts()` now asks for each weight and family once, and throws an error when the request URL is longer than 8192 characters.

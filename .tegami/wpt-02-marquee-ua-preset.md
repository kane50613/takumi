---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Legacy marquees take one inline box

A legacy `<marquee>` in an HTML template now takes one inline box with clipped overflow. For example, `<marquee style="width: 8em">News</marquee>` keeps that width beside adjacent text.

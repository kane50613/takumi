---
packages:
  takumi-cli: patch
  "@takumi-rs/cli": patch
  takumi-core: patch
  takumi-svg: patch
---

# Large pages render up to twice as fast from the CLI

`takumi` keeps the styles it computed while finding fonts and images, and lays out a page once for a PNG, JPEG, WebP, SVG, or `takumi paint`. A large page takes 0.9 s instead of 2.1 s. The output does not change.

---
packages:
  takumi-cli: patch
  "@takumi-rs/cli": patch
  takumi-core: patch
  takumi-svg: patch
---

# Large pages render up to twice as fast from the CLI

`takumi` styles and lays out a page once for a PNG, JPEG, WebP, SVG, or `takumi paint`, and no longer repeats the work to find fonts and images, read animations, and check for missing characters. A large page takes 0.9 s instead of 2.1 s. The output does not change.

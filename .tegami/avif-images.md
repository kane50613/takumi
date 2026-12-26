---
packages:
  takumi: minor
  takumi-core: minor
  "@takumi-rs/core": minor
---

# AVIF images are drawn

An `<img>`, a `background-image` or an image inside an SVG can now be an AVIF file, and `<picture>` takes a source with `type="image/avif"`. This covers 8, 10 and 12 bits, transparency, grids, and the rotation, mirroring and cropping that the file asks for.

Film grain is not drawn. Files that need more than one layer, and AVIF animations, still fail to load. The WebAssembly and PDF packages do not read AVIF.

In Rust, the new `avif` feature is on by default. It is not part of `image-decoding`, so a build without default features has to name it.

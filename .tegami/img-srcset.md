---
packages:
  takumi-core: minor
  takumi: minor
  "@takumi-rs/helpers": minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
  takumi-cli: minor
---

# `<img srcset sizes>` and `<picture>` work

- An `<img>` with `srcset` draws the candidate that fits the viewport and the device pixel ratio, and only that file is downloaded. A `2x` image lays out at half its pixels.
- `<picture>` takes the first `<source>` whose `media` and `type` apply. Its `width` and `height` size the image.
- JSX and HTML strings accept an `<img>` with `srcSet` and no `src`.

`Node::image_urls` still lists only `src`, since it has no viewport to choose with. To preload for a render, read `RenderNeeds::images`.

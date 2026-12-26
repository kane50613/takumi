---
packages:
  takumi-core: minor
  "@takumi-rs/helpers": minor
---

# `<img srcset sizes>` and `<picture>` work

- An `<img>` with `srcset` draws the candidate that fits the viewport and the device pixel ratio, and only that file is downloaded. A `2x` image lays out at half its pixels.
- `<picture>` takes the first `<source>` whose `media` and `type` apply. Its `width` and `height` size the image.
- JSX and HTML strings accept an `<img>` with `srcSet` and no `src`.

`Node::image_urls` lists every candidate. `RenderNeeds::images` lists the ones a render draws.

---
packages:
  takumi-js: minor
  takumi-paint: minor
---

# Type prefetched images and lazy loaders in `takumi-js`

Use `ImageSource` for an image with `src` and `data`, or `ImageLoader` when `data` can be a function. The paint tree's image type is available as `DecodedImage`. The `takumi-paint` entry still exports that type as `ImageSource`.

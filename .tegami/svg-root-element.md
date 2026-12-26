---
packages:
  takumi-core: patch
---

# An SVG is recognised by its root element

An image was read as SVG when `<svg` appeared anywhere in it.

- A URL with `<svg` in its query, or an HTML page with an inline SVG, is no longer read as an SVG.
- An SVG with a long comment or doctype before its root now reaches PDF and SVG output as an SVG.
- An SVG that mentions `<svg` in a leading comment keeps its `currentColor` in PDF and SVG output.

Inside an SVG, `<image>` draws `image/x-png`, `image/apng` and `image/pjpeg` data URLs, and `systemLanguage="EN"` matches as `en` does.

---
packages:
  "@takumi-rs/helpers": minor
  takumi-js: minor
---

# `fromHtml` and HTML inside JSX read markup as a browser does

`fromHtml()` and HTML strings inside JSX, such as Hono elements, now go through a parser of our own, which replaces the bundled `ultrahtml`.

- Text around a comment stays together. `<p>NOT <!-- note -->READY</p>` could lose part of its text.
- The contents of `<iframe>`, `<noscript>` and `<xmp>` stay text.
- A `>` inside a quoted attribute no longer ends the tag.
- Attribute names count in any letter case, so `<IMG SRC="…">` is an image.
- A double quote inside an SVG attribute, as in `font-family='"Geist"'`, is written as `&quot;` in the image.
- Long input parses faster.

---
packages:
  "@takumi-rs/helpers": patch
  takumi-js: patch
---

# `prepareImages` and `googleFonts` read CSS in one pass

- `prepareImages()` parses long style values faster. A closing bracket inside a quoted `url("…")` belongs to the address, and an address inside a comment is not fetched.
- `googleFonts()` with a `baseUrl` resolves relative font addresses against the stylesheet, as a browser does, also when the stylesheet was reached through a redirect.
- CSS escapes in an address are read, as in `url(my\ font.woff2)`.
- `googleFonts()` reads the `src` of a face only from its `src` descriptor, and the family name as written, also with quotes or brackets in it.

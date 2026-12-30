---
packages:
  "@takumi-rs/helpers": patch
  "@takumi-rs/core": patch
---

# Fetch images and fonts in every Node.js 18

Fetching an image or a font failed in Node.js 18.0 to 18.16, although `@takumi-rs/helpers` and `@takumi-rs/core` support Node.js 18. Both now work from 18.0 on.

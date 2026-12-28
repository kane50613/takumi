---
packages:
  takumi-core: patch
---

# `text-fit` works with soft hyphens and with tables across pages

With `text-fit` and `letter-spacing` or `word-spacing`, the hyphen at a soft hyphen stayed small and touched the letter before it, and some words made the render fail. The hyphen now scales with its text and counts toward the width of the line.

A PDF could fail to render when a table inside a `text-fit` paragraph continued on another page. It now breaks as any other table does.

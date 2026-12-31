---
packages:
  takumi-pdf: patch
---

# `pages` errors show the accepted object shape

A `pages` value that is not an object now throws an error that names the accepted shape (`{ first?, last?, odd?, even? }`). For a string such as `"A4"` it also says that paper size belongs in `size`. Invalid `pages.first` / `last` / `odd` / `even` entries also name `{ header?, footer? }`.

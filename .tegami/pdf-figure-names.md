---
packages:
  takumi-pdf: patch
---

# A figure in a tagged PDF is named after the image it shows

A `<figure>` with a hidden image before the visible one took the alternative text of the hidden one. It now takes the text of the first image it draws.

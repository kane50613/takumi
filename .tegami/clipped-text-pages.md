---
packages:
  takumi-pdf: patch
  "@takumi-rs/core": patch
---

# `background-clip: text` shows each page its own lines

In a PDF, a block with `background-clip: text` that breaks over pages drew all of its lines on top of each other on every page. Each page now shows only its own lines, and the gradient continues from page to page.

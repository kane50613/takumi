---
packages:
  takumi-pdf: patch
  "@takumi-rs/core": patch
---

# Table rows in PDFs have no lines between their cells

The backgrounds of cells that touch and share a color are now drawn as one rectangle. This removes the hairlines some PDF viewers showed between them, and makes PDFs with long tables smaller.

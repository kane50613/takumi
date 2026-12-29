---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
---

# Keep table columns aligned with the rows on each page

When a page break moves a row, Takumi uses the sections the table kept on that page to position its column backgrounds. The expected PDF and image output stays the same.

---
packages:
  takumi-pdf: minor
  takumi-core: minor
---

# Accept CSS lengths for PDF margins, page sizes, and viewports

`margin`, `size`, and `viewport` now accept CSS length strings such as `"2cm"`, `"1cm 2cm"`, `"letter landscape"`, `"210mm 297mm"`, and `{ width: "80mm" }` alongside numbers in CSS px.

---
packages:
  takumi-pdf: patch
---

# PDFs with images use less memory

An embedded JPEG or PNG keeps the bytes it came in, and a decoded image splits its transparency in place. Fonts, masks and patterns are no longer copied on their way into the file.

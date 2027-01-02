---
packages:
  takumi-pdf: patch
  takumi-cli: patch
  "@takumi-rs/cli": patch
---

# PDFs and page images show animations of headers, footers, and narrow pages at their end

The CLI draws a PDF or a page image when its CSS animations have ended. It now also counts animations in `--header` and `--footer`, and those in `@media` rules for the width between the margins.

---
packages:
  takumi-pdf: patch
---

# PDFs keep the reading direction of right-to-left text with marks

A glyph and its marks can share one character. Takumi now marks the surrounding text as right-to-left in the PDF even when several glyphs share that character. Copying text still depends on how the reader handles PDF reading order.

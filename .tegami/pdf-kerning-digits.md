---
packages:
  takumi-pdf: patch
  "@takumi-rs/core": patch
---

# PDFs with a lot of text are smaller

Spacing between glyphs is now written without digits that nobody can see. A long text of 900 paragraphs takes less than half the space, and no glyph moves by more than 0.05 thousandths of the font size.

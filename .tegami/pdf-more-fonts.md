---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# PDFs accept more fonts and use less memory

These fonts now work in a PDF. Before, the render failed.

- CFF fonts that use `div`, `dotsection` or arithmetic, or that draw an accented letter with `endchar`
- Fonts whose `post` table names fewer glyphs than the font has
- Fonts whose `hhea` table counts more or fewer advances than `hmtx` has
- Fonts with a record in the `name` table that points outside it, which the PDF leaves out

Interlaced grayscale and palette PNG images keep their bit depth in a PDF. They take less memory, and palette images make a smaller file.

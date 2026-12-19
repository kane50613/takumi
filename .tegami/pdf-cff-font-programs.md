---
packages:
  takumi-pdf: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
---

# Embed every PDF font as a CFF font program

PDFs embed each font as a CID-keyed CFF font program written from the glyph outlines, whether the font is TrueType, CFF, or variable. Variable fonts keep their curves as drawn instead of approximating them with quadratics, and the WebAssembly PDF chunk drops its font subsetter, shrinking by 18 KB brotli. Pages and copied text look and read the same. Fonts lose their TrueType hinting, which PDF viewers rarely apply, and a document set in a TrueType font grows by up to a tenth, while one set in a CFF font shrinks.

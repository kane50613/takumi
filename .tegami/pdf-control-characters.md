---
packages:
  takumi-pdf: patch
---

# Pasted control characters no longer stop a PDF

Text copied from a word processor can hold U+000B, its line break inside a paragraph, and other control characters nobody sees. The PDF failed with `No font the text can use draws (U+000B)`. It now shows the font's empty box there, as an image does, and copied text has a space. PDF/A, PDF/UA and `uncoveredText: "blank"` leave a gap instead of the box.

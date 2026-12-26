---
packages:
  takumi-cli: minor
---

# Render a PDF past the characters no font draws

`takumi pdf --uncovered-text placeholder` draws the font's placeholder glyph, most often an empty box, for a character no font draws, and `blank` leaves its space empty. The default, `error`, still fails the render and names the characters.

```sh
takumi pdf comment.html -o comment.pdf --uncovered-text placeholder
```

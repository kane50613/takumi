---
packages:
  takumi-js: patch
  takumi-pdf: patch
---

# Clearer errors and option hints for common mistakes

Calling `render()` with `format: "svg"` now points to `renderSvg()`, calling `renderAnimation()` with two arguments points to the single-object form, and unknown option warnings now hint at `timeMs`, `emoji`, `outline`, `size`, `pdfa`, `authors`, `description`, and `lang`.

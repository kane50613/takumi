---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# Repeated paragraphs render faster

Takumi can reuse the glyphs and positions of a whole paragraph when the text and font settings match. Longer paragraphs take up more of the font’s existing shaping budget.

---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-svg: patch
  takumi-pdf: patch
  takumi: patch
---

# Generated images sit in the line like any other image

An image from `content: url()` lays out and paints as an `<img>` in the same place would.
`takumi-core` no longer has `ReplacedInlineBox`, `VisualInlineBox`, `InlineBoxKind`, `MeasuredInlineBox` or `PaintedInline::inline_boxes`.

Measuring a render no longer lists an absolutely positioned box among text a second time, with no size.

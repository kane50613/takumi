---
packages:
  takumi-core: patch
---

# Compute math functions into a non-negative property's range

A math function now computes to 0 or more in these properties, as in Chrome:

- `width`, `height`, `min-width`, `min-height`, `max-width` and `max-height`
- the `padding` longhands and the `border-*-width` longhands
- `font-size` and `line-height`
- the SVG `r`, `rx`, `ry` and `stroke-width`

For example, `width: calc(1px * -infinity)` computes to `0px`, and `padding-left: calc(10% - 100px)` no longer resolves to a negative padding. Other properties, such as `row-gap`, still keep a negative result.

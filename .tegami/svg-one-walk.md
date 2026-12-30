---
packages:
  takumi-core: patch
  takumi: patch
  takumi-pdf: patch
---

# SVG markers, nested clips and `context-fill` draw as in Chrome

SVG files that use these features can now look different, both as images and inline:

- Markers on a closed path turn halfway between its last and its first segment, and both the first and the last vertex get theirs.
- A `clipPath` clipped by another one follows its own `clip-rule`.
- `context-fill` and `context-stroke` place gradients correctly in nested `use` elements, in markers and in a `symbol`.
- A `use` of a `symbol` applies its `x` and `y` before its `clip-path` and `filter`.
- An element drawn by `feImage` no longer takes `context-fill` from the filtered element.

---
packages:
  takumi-core: minor
---

# `outline-style: auto` encloses the content that overflows its box

A focus ring now encloses the text, child boxes, and transformed descendants that overflow the outlined element, as Chrome draws it. Before, the ring followed the element's border box alone.

```html
<!-- The ring now reaches the end of the text, past the 48px box -->
<div style="width: 48px; white-space: nowrap; outline: auto">Overflowing text</div>
```

- A box that clips its overflow keeps the ring at its border box.
- A link's ring also encloses the absolutely positioned boxes it contains.
- Around an inline element, the ring encloses the text in it and the descendants of the inline-blocks in it.
- Text inside a nested inline element with its own background or border stays outside the ring, as in Chrome.

#### Migration

`BoxPainter::pending_outline` takes the rects the outline encloses, which `NodePaint::outline` now holds instead of a `bool`. `OwnContent::inline_outlines` takes the focus rings from `NodePaint::inline_focus_rings`.

```diff
- painter.pending_outline(origin)
+ painter.pending_outline(origin, &OutlineRects::border_box(layout.size))
```

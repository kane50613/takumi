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

`BoxPainter::pending_outline` and `OwnContent::inline_outlines` take the rects an outline encloses. `OutlineRects::of` and `InlineFocusRing::of` collect them for a `NodePaint` as it paints.

```diff
- painter.pending_outline(origin)
+ let rects = OutlineRects::of(&scene.root, scene.results.view(), paint)?;
+ rects.and_then(|rects| painter.pending_outline(origin, &rects))
```

```diff
- content.inline_outlines(&font_style, layout, range)
+ let focus_rings = InlineFocusRing::of(&scene.root, scene.results.view(), paint)?;
+ content.inline_outlines(&font_style, layout, range, &focus_rings)
```

`BoxOutline::FocusRing` no longer holds the border box `size`, since the ring now follows the rects that `pending_outline` takes. A caller that read `size` has no replacement in this release.

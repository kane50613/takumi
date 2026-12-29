---
packages:
  takumi-core: minor
  takumi: patch
---

# Custom painters can read the box that owns each text fragment

In `takumi-core`, a text fragment exposes its render node and resolved style. Text with different colors or links can share the same font face. Use `replaced_boxes()` to visit images and other replaced boxes in source order.

#### Migration

```diff
- fn draw_glyph_run(&mut self, run: &TextFragment<'_>, style: &SizedFontStyle, fill: GlyphFill, frame: BoxFrame)
+ fn draw_glyph_run(&mut self, run: &TextFragment<'_>, fill: GlyphFill, frame: BoxFrame)

- let color = run.brush.color;
- let span = &painted.spans[run.brush.source_span_id.unwrap() as usize];
+ let color = run.style.color;
+ let node = run.node;

- lines.paint(&painted.spans, &style, frame, device);
+ lines.paint(frame, device);

- painted.paint(&style, origin, device);
+ painted.paint(origin, device);

- let replaced = resolve_inline_box(positioned, item, layout);
+ for (positioned, replaced) in painted.replaced_boxes() {
+     draw(replaced.node, replaced.layout);
+ }
```

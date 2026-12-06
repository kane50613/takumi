---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-svg: patch
  takumi-pdf: patch
---

# Outlines paint in Chrome's order, over the inline-blocks inside them

An `outline` on an inline element now paints over the inline-blocks and images inside it, as in Chrome. It used to paint under them, so an opaque box hid the corners of a rounded outline.

```html
<span style="outline: 3px solid blue; border-radius: 12px"
  >text <span style="display: inline-block; background: silver">box</span></span
>
```

Overlapping outlines also stack as they do in Chrome:

- A parent's outline paints over its children's outlines, and an outer inline element's over the inline elements inside it.
- A positioned or transformed child paints over the outlines of the boxes around it.
- A block inside an inline element paints its outline between the outlines of the inline elements before and after it.

In a tagged PDF, an inline element's outline is now marked as an artifact, like a box's outline.

#### Migration

`InlineRunLayout` no longer has an `outline_rects` field, because the text no longer paints inline outlines. `ChunkPart` has a new `InlineOutlines` variant, and `NodePaint` has new `inline_outlines` and `outline` fields. Paint an `InlineOutlines` chunk with `OwnContent::inline_outlines` and `InlineOutlines::paint`.

```diff
 match chunk.part {
+  ChunkPart::InlineOutlines(range) => {
+    if let Some(outlines) = content.inline_outlines(&font_style, layout, range) {
+      outlines.paint(origin, |_| true, device);
+    }
+  }
   ChunkPart::Outline => { /* … */ }
 }
```

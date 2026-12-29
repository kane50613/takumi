---
packages:
  takumi-core: minor
  takumi: patch
  takumi-pdf: patch
  takumi-svg: patch
  takumi-raster: patch
---

# Keep each layout's lines with its fragments

When you lay out a tree at two widths, you can still measure or paint the first layout after computing the second. A streamed page releases its lines as soon as the painter finishes with them.

#### Migration

Pass the scene view to `OwnContent::of_paint` in `takumi-core`. Lines and outlines now come from that fragment, so neither lookup needs a layout rectangle.

```diff
- let content = OwnContent::of_paint(scene.root, node, paint);
- let items = content.fragment_items(&style, layout);
- let outlines = content.inline_outlines(&style, layout, range);
+ let content = OwnContent::of_paint(scene, node, paint);
+ let items = content.fragment_items(&style);
+ let outlines = content.inline_outlines(&style, range);
```

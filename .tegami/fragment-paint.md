---
packages:
  takumi-core: minor
  takumi-pdf: patch
  "@takumi-rs/core": patch
---

# Read each fragment's position from its paint

If you draw a scene with `takumi-core`, you can visit fragments in any order. Each `NodePaint` identifies its fragment and places its border box in the coordinate space used for pixel snapping.

In a PDF, a block with `background-clip: text` that breaks over pages shows on each page only the lines of that page. Every page used to show all of its lines on top of each other. Its gradient now continues from page to page.

#### Migration

```diff
- let layout = scene.enter(paint)?;
- let offset = node.context.box_paint_offset(layout);
- let index = node.context.fragment_index();
- let content = OwnContent::of(node);
+ let layout = paint.layout(scene.results)?;
+ let offset = paint.paint_offset;
+ let index = paint.fragment_index;
+ let content = OwnContent::of_paint(scene.root, node, paint);
```

Use `scene.results.fragment_layout(paint.node_id, index)?` for the layout relative to the parent. When matching `OwnContent::Inline` or `OwnContent::InlineLayer`, the last field is the fragment index.

```diff
- let column = table.node_at_path(&background.path)?;
- let origin = container.origin + replaced.layout.location;
+ let column = background.node;
+ let origin = container.origin + replaced.offset;
```

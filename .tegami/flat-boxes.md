---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-svg: patch
  takumi-pdf: patch
---

# Read the boxes of a document from one list

`takumi-core` now keeps a document's boxes in one `Boxes` list in document order. Layout, painting and PDF tags all name a box by its `BoxId`, its place in that list.

`Boxes::from_node` replaces `RenderNode::from_node`. A `BoxRef` borrows one box and finds its parent, children and descendants. `LayoutResults` answers what `LayoutView` did.

#### Migration

```diff
- let root = RenderNode::from_node(&context, node);
- let results = LayoutResults::compute_document(&root, viewport.into());
+ let boxes = Boxes::from_node(&context, node);
+ let results = LayoutResults::compute_document(&boxes, viewport.into());
```

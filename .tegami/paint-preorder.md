---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-svg: patch
  takumi-pdf: patch
  takumi: patch
---

# Paint the boxes selected during layout

Painting now tracks each box by its range in document order. The paint tree export still lists child indices.

In `takumi-core`, use `paint.resolve(root)` to find a box and `paint.path_in(root)` to export its child indices. Clip and effect owners are now ranges in preorder. The start identifies the owner. The end is the first box outside its subtree.

#### Migration

```diff
- let node = root.node_at_path(&paint.path);
+ let node = paint.resolve(root);
```

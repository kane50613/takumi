---
packages:
  takumi-core: minor
  takumi-pdf: patch
---

# Use the document's box order for PDF links and tags

A box now keeps its position in the document tree across layout and painting. Anonymous boxes and generated content have positions of their own. Each document starts at zero.

In `takumi-core`, read `RenderNode.order` instead of `RenderContext::box_id()`. To find an inline descendant, resolve its paint with `NodePaint::resolve` instead of following `OrderedChild.inline_path`.

When attaching already styled children to a layout root, use `root.with_children(children)` so the whole tree is numbered together.

#### Migration

```diff
- let id = node.context.box_id();
+ let id = node.order;
```

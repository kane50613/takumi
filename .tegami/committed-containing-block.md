---
packages:
  takumi-core: minor
---

# Read a positioned box's containing block from the box itself

Streamed and finished pages now record the containing block when the parent places a box. A table header or footer repeats the version the parent chose, even if the table tried another size.

#### Migration

In `takumi-core`, read the containing block directly from a child returned by `LayoutView::box_children`. The `Live` variant now borrows `LayoutResults` directly.

```diff
- let container = view.hoisted_cb(parent, child);
+ let container = child.hoisted_cb;
```

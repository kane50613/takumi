---
packages:
  takumi-core: minor
  takumi: patch
  takumi-pdf: patch
---

# Share resolved styles across matching boxes

Cells with the same declarations and inherited values now share their computed properties, sizing and colour. Each tree discards its style lookup table once it has built its boxes. Text decorations still follow the ancestors of each box.

#### Migration

In `takumi-core`, read the computed properties by reference. The box shares the whole resolved style, so the properties no longer need their own `Rc`.

```diff
- let style = node.context.style.as_ref();
+ let style = &node.context.style;
```

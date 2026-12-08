---
packages:
  takumi-core: minor
---

# `RenderNeeds` lists are sorted `Vec`s, and `with_attributes` takes any pairs

`RenderNeeds::images`, `faces`, `font_files`, and `loaded_font_files` are now `Vec`s instead of `BTreeSet`s. They keep the same order, sorted with each entry once.

`Node::with_attributes` now takes any name and value pairs, so an array of string slices works without building a `BTreeMap` first. A `BTreeMap` still works.

```rust
let node = Node::container([]).with_attributes([("data-state", "ready")]);
```

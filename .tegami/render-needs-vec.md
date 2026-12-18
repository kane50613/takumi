---
packages:
  takumi-core: major
  takumi: major
---

# `RenderNeeds` lists are sorted `Vec`s, and `with_attributes` takes any pairs

`RenderNeeds::images`, `faces`, `font_files`, and `loaded_font_files` are now `Vec`s instead of `BTreeSet`s. They keep the same order, sorted with each entry once.

`Node::with_attributes` now takes any name and value pairs, so an array of string slices works without building a `BTreeMap` first. A typed `BTreeMap` still works, but one whose key and value types come from `.into()` no longer infers them.

```rust
let node = Node::container([]).with_attributes([("data-state", "ready")]);
```

#### Migration

```diff
- let images: BTreeSet<String> = needs.images;
+ let images: BTreeSet<String> = needs.images.into_iter().collect();
- node.with_attributes(BTreeMap::from([("alt".into(), "text".into())]))
+ node.with_attributes([("alt", "text")])
```

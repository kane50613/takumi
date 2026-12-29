---
packages:
  takumi-core: minor
---

# CSS rule objects are one `CssRule` type

`takumi-core` now has one `CssRule` for every rule written as an object. It replaces `StyleRule`, `AnimationRule`, `AnimationStep`, `MediaRule`, `SupportsRule` and `LayerRule`. The objects you pass as `css` from JavaScript stay the same.

`StyleDeclarationBlock::has_important()` replaces the `importance` field and `DeclarationImportance`.

```rust
// Before
matches!(source, CssSource::Media(_) | CssSource::Layer(_));
!block.importance.is_empty();

// After
matches!(source, CssSource::Rule(_));
block.has_important();
```

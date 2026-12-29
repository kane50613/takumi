---
packages:
  takumi-core: minor
---

# CSS rule objects are one `CssRule` type

`takumi-core` now has one `CssRule` for every rule written as an object. It replaces `StyleRule`, `AnimationRule`, `AnimationStep`, `MediaRule`, `SupportsRule` and `LayerRule`. The objects you pass as `css` from JavaScript stay the same.

`CssRule` does not tell which kind of rule it holds. `StyleDeclarationBlock::has_important()` replaces the `importance` field and `DeclarationImportance`.

#### Migration

```diff
- !matches!(source, CssSource::Text(_))
+ matches!(source, CssSource::Rule(_))

- !block.importance.is_empty()
+ block.has_important()
```

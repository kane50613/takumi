---
packages:
  takumi-core: minor
---

# CSS rule objects are one `CssRule` type

`takumi-core` now has one `CssRule` for every rule written as an object. It replaces `StyleRule`, `AnimationRule`, `AnimationStep`, `MediaRule`, `SupportsRule` and `LayerRule`. The objects you pass as `css` from JavaScript stay the same.

A `CssRule` comes from deserializing a `CssSource`. It has no public constructor, and it does not tell its kind, selector or query. `StyleDeclarationBlock::has_important()` replaces the `importance` field and `DeclarationImportance`.

#### Migration

```diff
- let rule: StyleRule = serde_json::from_value(value)?;
+ let source: CssSource = serde_json::from_value(value)?;

- !matches!(source, CssSource::Text(_))
+ matches!(source, CssSource::Rule(_))

- !block.importance.is_empty()
+ block.has_important()
```

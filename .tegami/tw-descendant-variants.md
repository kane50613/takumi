---
packages:
  takumi-core: patch
---

# Arbitrary variants that style other elements

`tw` classes now accept arbitrary variants whose selector reaches past the element, such as `[&_p]:` for its descendant paragraphs, `[&>*]:` for its children, and `[.dark_&]:` for the element inside a `.dark` ancestor. They match with the specificity of the selector Tailwind compiles, so `[&_p]:` outweighs a plain utility on the paragraph.

```tsx
<div tw="[&_p]:text-sm [&>*]:mt-2 [.dark_&]:bg-black">
  <p>Small text with a top margin</p>
</div>
```

A selector variant written after `before:` or `after:`, as in `before:first:`, now matches nothing, as in Tailwind.

#### Migration

Write the selector variant before the pseudo-element variant.

```diff
-<div tw="before:first:content-['x']" />
+<div tw="first:before:content-['x']" />
```

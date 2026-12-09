---
packages:
  takumi-core: minor
---

# Arbitrary variants that style other elements

`tw` classes now accept arbitrary variants whose selector reaches past the element, such as `[&_p]:` for its descendant paragraphs, `[&>*]:` for its children, and `[.dark_&]:` for the element inside a `.dark` ancestor. A bracketed selector without `&`, such as `[p]:`, applies to the element when it matches, as Tailwind reads it as `&:is(p)`. These rules match with the specificity of the selector Tailwind compiles, so `[&_p]:` outweighs a plain utility on the paragraph.

```tsx
<div tw="[&_p]:text-sm [&>*]:mt-2 [.dark_&]:bg-black">
  <p>Small text with a top margin</p>
</div>
```

Write `before:` and `after:` after such a variant, as in `[&_li]:before:`. A class with the selector variant after them is ignored.

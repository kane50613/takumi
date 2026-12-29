---
packages:
  takumi-core: patch
---

# Tailwind variants can match attributes, children, and siblings

In `tw`, use `*:` for direct children and `**:` for all descendants. The `aria-*`, `data-*`, and form variants read the attributes in your input. You can also match a parent with `has-*`, an ancestor with `in-*` or `group-*`, and an earlier sibling with `peer-*`.

```tsx
<div tw="group" data-state="open">
  <span tw="group-data-[state=open]:text-blue-600">Open</span>
</div>

// Before
// The label kept its inherited color.

// After
// The label is blue.
```

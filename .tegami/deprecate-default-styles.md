---
packages:
  "@takumi-rs/helpers": minor
  takumi-js: minor
---

# `defaultStyles` is deprecated, use a style sheet

The `defaultStyles` option of `jsx` and `fromJsx()` and the exported `defaultStylePresets` still work and go away in v3. Your own CSS wins over the browser defaults of an element, so a rule does the same.

```tsx
// Before
await render(<Card />, { jsx: { defaultStyles: false } });

// After
await render(<Card />, { css: "* { all: unset }" });
```

---
packages:
  "@takumi-rs/helpers": minor
  takumi-js: minor
---

# `defaultStyles` is deprecated, use a style sheet

The `defaultStyles` option of `jsx` and `fromJsx()` and the exported `defaultStylePresets` still work and go away in v3. Your own CSS wins over the browser defaults of an element, so a rule does the same.

#### Migration

An entry replaced all defaults of an element. A rule changes only what it names. In the `base` layer, `tw` classes still win.

```diff
- await render(<Card />, {
-   jsx: {
-     defaultStyles: { ...defaultStylePresets, h1: { ...defaultStylePresets.h1, margin: 0 } },
-   },
- });
+ await render(<Card />, { css: "@layer base { h1 { margin: 0 } }" });
```

In place of `defaultStyles: false`, reset what you need, such as `@layer base { h1, h2, p, ul { margin: 0; padding: 0 } }`.

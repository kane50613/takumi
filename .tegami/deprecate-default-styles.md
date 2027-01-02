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

For no defaults, as with `defaultStyles: false`, use this rule. Only `<bdo>` keeps its text direction.

```css
@layer base {
  :where(:not(img, svg, svg *)) {
    all: unset;
  }
}
```

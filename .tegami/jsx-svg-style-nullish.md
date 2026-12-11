---
packages:
  "@takumi-rs/helpers": patch
---

# An SVG style leaves out empty values as React does

JSX converted to an SVG now skips a `style` entry whose value is `undefined`, `null`, a boolean, or an empty string, and leaves out an empty `style` attribute, as React DOM does. Before, the SVG markup carried values such as `transform:undefined`.

```tsx
<svg style={{ transform: undefined, fill: "red" }} />
// Before: <svg style="transform:undefined;fill:red">
// After: <svg style="fill:red">
```

---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-core: patch
  takumi-js: patch
  takumi-pdf: patch
  takumi-paint: patch
  takumi: patch
---

# Unknown style object names log a warning

When a React `style` object contains a property name takumi does not support, such as `bakgroundColor` or `msrgin`, the render now warns once telling you to check its spelling. Genuine vendor-prefixed properties (with an uppercase letter after `Webkit`, `Moz`, or `ms`) and inert ones such as `cursor` and `pointerEvents` remain quiet.

```tsx
await render(<div style={{ bakgroundColor: "red" }} />, { width: 100, height: 50 });

// Before: no warning
// After:  takumi: ignoring the property `bakgroundColor` in a `style` object, since takumi does not support it. Check its spelling.
```

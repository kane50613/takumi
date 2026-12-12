---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# `strict` fails a render on its warnings

`strict: true` rejects a render that gives any warning, and `strict: ["missing-glyph"]` rejects one that gives a warning of those codes, with a `TakumiError` whose `code` is `"warnings"` and whose `warnings` lists the ones that failed it. `isTakumiError` recognizes the error from any takumi package, where `instanceof` cannot, since each bundles its own copy of the class.

```tsx
await render(<Card />, { width: 1200, height: 630, strict: ["missing-glyph"] });
```

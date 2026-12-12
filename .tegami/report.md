---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
---

# `report: true` resolves a render to its output and warnings

`render`, `renderSvg`, `measure`, and `renderAnimation`, a renderer's methods of the same names, and `takumi-pdf`'s `render` take `report: true`, which resolves to `{ output, warnings }` instead of the output alone. Each warning has a `code` and a `message`, so a caller can log a render's warnings with the request they belong to, or assert on them in a test.

```tsx
const { output, warnings } = await render(<Card />, { width: 1200, height: 630, report: true });
```

---
packages:
  takumi-core: patch
  takumi-paint: patch
---

# A text run's `lineHeight` reports the `line-height` you set

A run's `lineHeight` now gives the line height its box uses, so an exporter that rebuilds text boxes spaces lines as the layout did. Before, it gave the font's ascent plus descent, whatever `line-height` said.

```tsx
const tree = await paint(<h1 style={{ fontSize: 64, lineHeight: 1.2 }}>Title</h1>, { width: 800 });
// Before: run.lineHeight === 83, Geist's ascent plus descent at 64px
// After: run.lineHeight === 76.796875, 64px × 1.2
```

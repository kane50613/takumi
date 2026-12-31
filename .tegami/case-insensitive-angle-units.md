---
packages:
  takumi-core: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
---

# CSS angle units match case-insensitively

CSS angle units (`deg`, `grad`, `rad`, and `turn`) now parse in any letter case, matching the CSS Values specification.

```tsx
<div style={{ transform: "rotate(90DEG)" }} />

// Before: ignored
// After:  rotated by 90 degrees
```

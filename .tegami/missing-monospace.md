---
packages:
  takumi-core: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
  takumi-js: patch
---

# Warn when no font provides `monospace`

When text uses `monospace`, Takumi warns if it has to fall back to a font that may have variable character widths. Assign the keyword to a fixed-width font to clear the warning.

```ts
// Before
const fonts = [{ data }];

// After
const fonts = [{ data, generic: "monospace" }];
```

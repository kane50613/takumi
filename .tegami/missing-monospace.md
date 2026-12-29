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

Takumi warns when a font stack reaches `monospace` and no font provides it. It also stops warning about missing named families after the first available family. For example, `'Geist Mono', Courier, monospace` produces no warnings when Geist Mono is available. Assign the keyword to a fixed-width font to clear the warning.

```ts
// Before
const fonts = [{ data }];

// After
const fonts = [{ data, generic: "monospace" }];
```

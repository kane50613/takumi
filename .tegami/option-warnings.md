---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/image-response": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# Options warn when values are changed silently

Rendering a JPEG or lossy WebP with `quality` above 100 warns that it was clamped to 100. Still renders with `dithering: "floyd-steinberg"` warn that they use `"ordered-bayer"`. Each render reports warnings to its `onWarning` callback if present. The console prints each warning once per process.

```ts
await render(<div />, { width: 100, height: 50, format: "jpeg", quality: 200, onWarning });

// Before: no warning
// After:  onWarning({ code: "unknown-option", message: "clamped `quality` from 200 to 100, since `quality` must be a number from 0 to 100." })
```

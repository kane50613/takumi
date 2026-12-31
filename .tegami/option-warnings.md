---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/image-response": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# Options warn when values are changed silently

Passing a lossy encoding `quality` above 100 for JPEG or lossy WebP now warns once on the rendering call (still or animation, prepared or direct) that the value is clamped to 100. Passing `dithering: "floyd-steinberg"` warns once that it is treated as `"ordered-bayer"`. `measure()` and `renderSvg()` stay quiet, and PNG stays quiet for quality warnings (dithering warnings still apply to PNG).

```ts
await render(<div />, { width: 100, height: 50, format: "jpeg", quality: 200, onWarning });

// Before: no warning
// After:  onWarning({ code: "unknown-option", message: "clamped `quality` from 200 to 100, since `quality` must be a number from 0 to 100." })
```

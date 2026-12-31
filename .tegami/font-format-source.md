---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/helpers": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Fonts name the source that could not be read

When a font fails to load because its format is unsupported, the error now names the font, its URL (without credentials, query, or fragment), or its byte length. Data URLs report `data URL` and their byte length even with tabs or leading spaces.

```ts
await renderer.registerFont({ name: "MyFont", data: badBytes });

// Before: Error: Unsupported font format
// After:  Error: Unsupported font format (MyFont, 2 bytes)
```

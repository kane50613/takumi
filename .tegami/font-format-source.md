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

When a font fails to decode, the error identifies it by name, URL, or byte length. URLs from `fonts` and `fontFromUrl` omit credentials, queries, and fragments. Data URLs are labeled `data URL` with the byte length when available.

```ts
await renderer.registerFont({ name: "MyFont", data: badBytes });

// Before: Error: Unsupported font format
// After:  Error: Unsupported font format (MyFont, 2 bytes)
```

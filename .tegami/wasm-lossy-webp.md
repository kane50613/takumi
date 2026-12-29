---
packages:
  "@takumi-rs/wasm": minor
---

# Setting `quality` now makes WebP lossy in WebAssembly

`render` and `renderAnimation` previously ignored `quality` for WebP. To keep lossless output, omit `quality` or set `lossless: true`. Setting `lossless: false` without a quality uses `75`.

```ts
// Before
await renderer.render(node, { format: "webp", quality: 80 }); // Lossless

// After
await renderer.render(node, { format: "webp", quality: 80 }); // Lossy
await renderer.render(node, { format: "webp" }); // Lossless
```

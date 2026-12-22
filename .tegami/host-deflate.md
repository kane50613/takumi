---
packages:
  "@takumi-rs/wasm": patch
---

# Render large PNG images faster with Wasm

Rendering a large PNG can finish sooner in Node.js and Bun. The PNG bytes can change even when every pixel stays the same.

```ts
const png = await renderer.render(card, { width: 1200, height: 630, format: "png" });

// Before and after, the PNG decodes to the same pixels.
// Compare the raw pixels if you need to check the rendered image.
const pixels = await renderer.render(card, { width: 1200, height: 630, format: "raw" });
```

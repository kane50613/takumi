---
packages:
  takumi-core: patch
  "@takumi-rs/wasm": patch
---

# Get smaller PNGs for cards with flat backgrounds

Wasm can render text on a solid background faster and produce a smaller PNG. The same render call still produces the same pixels. Compressed bytes can change.

```ts
const png = await renderer.render(card, { width: 1200, height: 630, format: "png" });

// Compare pixels across versions even if the PNG bytes differ.
const rgba = await renderer.render(card, { width: 1200, height: 630, format: "raw" });
```

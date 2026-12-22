---
packages:
  takumi-js: patch
---

# Keep font fallback in the order passed to `new Renderer()`

The first render still loads fonts in parallel. If two faces match the same text, the order in `fonts` now decides which one draws it, even when the second file downloads first.

```ts
const renderer = new Renderer({
  fonts: [
    { name: "Body", key: "primary", data: loadPrimary },
    { name: "Body", key: "alternate", data: loadAlternate },
  ],
});

// Before, whichever file loaded first could supply the glyph.
// After, the primary face takes precedence when both contain it.
await renderer.render('<div style="font-family:Body">Title</div>');
```

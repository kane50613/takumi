---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# An `images` entry can hold raw RGBA pixels

An entry's `data` takes raw RGBA pixels as `{ width, height, data }`, besides encoded image bytes, so an `<img>` in HTML can draw pixels a program produced by naming the entry's `src`.

```ts
await render(html`<img src="frame" style="width: 640px; height: 360px" />`, {
  images: [{ src: "frame", data: { width: 640, height: 360, data: pixels } }],
});
```

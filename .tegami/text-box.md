---
packages:
  takumi-svg: minor
  takumi-raster: minor
  takumi-core: minor
  takumi: minor
  takumi-pdf: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# `text-box` trims the space above and below text

```jsx
<div style={{ padding: 16, textBox: "trim-both cap alphabetic" }}>Buy now</div>
```

With `textBox` on a button or a title, its text is measured from the cap height of the first line to the baseline of the last. Equal padding then looks equal above and below the label. `text-box-trim` and `text-box-edge` work on their own too.

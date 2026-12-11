---
packages:
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Fractional sizes and times render instead of throwing

`width`, `height`, `timeMs`, `fps`, and a scene's `durationMs` now round a fractional number to the nearest integer, so a size computed as `width * devicePixelRatio` renders. A `quality` above 100 renders at 100. A value that cannot fit, such as a negative `width`, throws an error that names the option.

```ts
await render(node, { width: 333.5, height: 175.2, timeMs: 33.33 });
// Before: throws "invalid type: floating point `333.5`, expected u32"
// After: renders 334 by 175 pixels at 33 ms

await render(node, { width: -1, height: 8 });
// Before: throws "invalid value: integer `-1`, expected u32"
// After: throws "`width` must be a number from 0 to 4294967295, got -1"
```

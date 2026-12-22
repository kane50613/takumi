---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# `onWarning` receives a render's warnings, and can reject it

Every render, measure, PDF, and paint call, and `ImageResponse`, takes `onWarning`. It receives each warning as `{ code, message }` in place of the console. An error it throws rejects the call, so a build can fail on a missing glyph or a style Takumi does not support.

```ts
await render(<Card />, {
  width: 1200,
  height: 630,
  onWarning(warning) {
    if (warning.code === "missing-glyph") {
      throw new Error(warning.message);
    }
  },
});
```

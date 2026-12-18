---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# `text()` and `googleFonts()` take one options object

`text()` takes its content and style in one object, as `container()` and `image()` do. `googleFonts()` takes only `{ families }`, without the bare family list.

#### Migration

```diff
- text("Hello", { fontSize: 48 })
+ text({ text: "Hello", style: { fontSize: 48 } })

- await googleFonts(["Inter", "Noto Sans JP"]);
+ await googleFonts({ families: ["Inter", "Noto Sans JP"] });
```

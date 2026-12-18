---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# `googleFonts()` takes one options object

`googleFonts()` takes only `{ families }`, without the bare family list.

#### Migration

```diff
- await googleFonts(["Inter", "Noto Sans JP"]);
+ await googleFonts({ families: ["Inter", "Noto Sans JP"] });
```

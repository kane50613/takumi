---
packages:
  takumi-js: major
---

# `takumi-js` and `takumi-js/wasm` export everything

The helpers and `ImageResponse` now come from the two entries a render already imports: `takumi-js` for the native binding and `takumi-js/wasm` for WebAssembly. `takumi-js/node` keeps the native `Renderer`. `takumi-js/response` and `takumi-js/helpers` stay for v3 as aliases of `takumi-js`, so libraries that import them keep working, and leave in v4.

#### Migration

```diff
- import { ImageResponse } from "takumi-js/response";
- import { googleFonts } from "takumi-js/helpers";
+ import { googleFonts, ImageResponse } from "takumi-js";
```

| Removed                   | Import instead             |
| ------------------------- | -------------------------- |
| `takumi-js/helpers/jsx`   | `takumi-js`                |
| `takumi-js/wasm/response` | `takumi-js/wasm`           |
| `takumi-js/wasm/no-init`  | `@takumi-rs/wasm`          |
| `takumi-js/wasm-url`      | `@takumi-rs/wasm/wasm-url` |

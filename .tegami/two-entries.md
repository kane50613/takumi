---
packages:
  takumi-js: major
---

# `ImageResponse` and the helpers come from `takumi-js` and `takumi-js/wasm`

`ImageResponse`, `googleFonts`, and the other helpers now come from the entry a render already imports:

- `takumi-js` renders with the native binding.
- `takumi-js/wasm` renders with WebAssembly.
- `takumi-js/node`, `takumi-js/response`, and `takumi-js/helpers` stay for v3 as aliases of `takumi-js`, so an import of a name `takumi-js` still exports keeps working. A name `takumi-js` no longer exports, such as `logger`, needs the migration in its own entry. The aliases leave in v4.

#### Migration

```diff
- import { ImageResponse } from "takumi-js/response";
- import { googleFonts } from "takumi-js/helpers";
+ import { googleFonts, ImageResponse } from "takumi-js";
```

`takumi-js/wasm` exports `ImageResponse` by name, so a default import changes too:

```diff
- import ImageResponse from "takumi-js/wasm/response";
+ import { ImageResponse } from "takumi-js/wasm";
```

| Removed                   | Import instead             |
| ------------------------- | -------------------------- |
| `takumi-js/helpers/jsx`   | `takumi-js`                |
| `takumi-js/wasm/response` | `takumi-js/wasm`           |
| `takumi-js/wasm/no-init`  | `@takumi-rs/wasm`          |
| `takumi-js/wasm-url`      | `@takumi-rs/wasm/wasm-url` |

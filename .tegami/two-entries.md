---
packages:
  takumi-js: major
---

# `ImageResponse` and the helpers come from `takumi-js`

`ImageResponse`, `googleFonts`, and the other helpers now come from `takumi-js`, the import every render already uses. `takumi-js/node`, `takumi-js/response`, and `takumi-js/helpers` stay for v3 as aliases of `takumi-js`, and `takumi-js/helpers` adds the deprecated node builders, so an import of a name `takumi-js` still exports keeps working. A name `takumi-js` no longer exports, such as `logger`, needs the migration in its own entry. The aliases leave in v4.

#### Migration

```diff
- import { ImageResponse } from "takumi-js/response";
- import { googleFonts } from "takumi-js/helpers";
+ import { googleFonts, ImageResponse } from "takumi-js";
```

| Removed                   | Import instead             |
| ------------------------- | -------------------------- |
| `takumi-js/helpers/jsx`   | `takumi-js`                |
| `takumi-js/wasm`          | `takumi-js`                |
| `takumi-js/wasm/response` | `takumi-js`                |
| `takumi-js/wasm/no-init`  | `@takumi-rs/wasm`          |
| `takumi-js/wasm-url`      | `@takumi-rs/wasm/wasm-url` |

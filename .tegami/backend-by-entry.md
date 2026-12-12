---
packages:
  takumi-js: major
---

# The entry point picks the backend

`takumi-js` renders with the native binding, and `takumi-js/wasm` with WebAssembly, whatever export conditions the bundler sets. Both export `render`, `measure`, `renderSvg`, `renderAnimation`, and `cache`, and `ImageResponse` comes from `takumi-js/response` and the new `takumi-js/wasm/response`. Nitro's Node.js and Bun presets now render natively without `exportConditions: ["!unwasm"]`.

`takumi-js/wasm` still exports the WebAssembly `Renderer`, `init`, and the binary as its default export. Its `RenderOptions` and the other option types now describe its `render`, so they take its `renderer` and `module`.

#### Migration

A Worker, an edge runtime, Deno, or a browser imports from `takumi-js/wasm`:

```diff
- import { ImageResponse } from "takumi-js/response";
+ import { ImageResponse } from "takumi-js/wasm/response";
```

`module` moved from `takumi-js` to `takumi-js/wasm`:

```diff
- import { render } from "takumi-js";
- import wasmUrl from "takumi-js/wasm-url";
-
- await render(node, { module: readFile(wasmUrl) });
+ import { render } from "takumi-js/wasm";
+
+ await render(node);
```

---
packages:
  takumi-js: major
---

# The entry point picks the backend

`takumi-js` renders with the native binding, and `takumi-js/wasm` with WebAssembly, whatever export conditions the bundler sets. Both export `render`, `measure`, `renderSvg`, `renderAnimation`, and `cache`, and `ImageResponse` comes from `takumi-js/response` and the new `takumi-js/wasm/response`. Nitro's Node.js and Bun presets now render natively without `exportConditions: ["!unwasm"]`.

`takumi-js` no longer falls back to WebAssembly in a WebContainer, such as StackBlitz. Its error there says to render with `takumi-js/wasm`.

`takumi-js/wasm` still exports the WebAssembly `Renderer` and `init`, but no longer the binary as its default export, since loading that binary in Node.js instantiated it before a `module` could. Import it from `@takumi-rs/wasm/auto`. Its `RenderOptions` and the other option types now describe its `render`, so they take its `renderer` and `module`.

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

The binary moved from `takumi-js/wasm` to `@takumi-rs/wasm/auto`:

```diff
- import wasm, { init, Renderer } from "takumi-js/wasm";
+ import wasm from "@takumi-rs/wasm/auto";
+ import { init, Renderer } from "takumi-js/wasm";
```

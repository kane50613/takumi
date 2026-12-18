---
packages:
  takumi-paint: major
---

# `takumi-paint` re-exports `takumi-js/paint`, and leaves in v4

`takumi-paint` now re-exports `takumi-js/paint` and no longer ships a WebAssembly binary of its own. It paints on the renderer `takumi-js/wasm` renders images on. It stays for v3 and is removed in v4, so import from `takumi-js/paint` instead.

- `createRenderer` is the one from `takumi-js/wasm`. It has no `paint` method, so a tree from a renderer of your own goes through `paint(input, { renderer })`.
- The `takumi-paint/no-init`, `takumi-paint/next`, and `takumi-paint/wasm-url` entries are removed. Pass the binary from `@takumi-rs/wasm/wasm-url` as `module`.
- A paint after `dispose()` rejects with "This renderer has been disposed".

#### Migration

```diff
- import { createRenderer } from "takumi-paint/no-init";
- import wasmUrl from "takumi-paint/wasm-url";
+ import { createRenderer, paint } from "takumi-js/paint";
+ import wasmUrl from "@takumi-rs/wasm/wasm-url";

- using painter = createRenderer({ module: wasmUrl });
- const tree = await painter.paint(<Slide />);
+ using renderer = createRenderer({ module: fetch(wasmUrl) });
+ const tree = await paint(<Slide />, { renderer });
```

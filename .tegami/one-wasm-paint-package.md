---
packages:
  takumi-paint: major
---

# `takumi-paint` re-exports `takumi-js/paint`

`takumi-paint` now re-exports `takumi-js/paint` and no longer ships a WebAssembly binary of its own. It paints on the renderer `takumi-js/wasm` renders images on.

- The `takumi-paint/no-init`, `takumi-paint/next`, and `takumi-paint/wasm-url` entries are removed. Pass the binary from `@takumi-rs/wasm/wasm-url` as `module`.
- A paint after `dispose()` rejects with "This renderer has been disposed".

#### Migration

```diff
- import { createRenderer } from "takumi-paint/no-init";
- import wasmUrl from "takumi-paint/wasm-url";
+ import { createRenderer } from "takumi-js/paint";
+ import wasmUrl from "@takumi-rs/wasm/wasm-url";

- using painter = createRenderer({ module: wasmUrl });
+ using painter = createRenderer({ module: fetch(wasmUrl) });
```

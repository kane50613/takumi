---
packages:
  takumi-pdf: major
---

# `takumi-pdf` re-exports `takumi-js/pdf` and `takumi-js/wasm/pdf`

`takumi-pdf` now re-exports `takumi-js/pdf` on Node.js, Bun, and Deno, and `takumi-js/wasm/pdf` everywhere else. It no longer ships a WebAssembly binary of its own.

- On Node.js and Bun, PDFs render on the `@takumi-rs/core` addon and no longer fall back to WebAssembly when the addon is missing. Import `takumi-js/wasm/pdf` on such a runtime.
- The `takumi-pdf/no-init`, `takumi-pdf/next`, and `takumi-pdf/wasm-url` entries are removed. Pass the binary from `@takumi-rs/wasm/wasm-url` as `module`.
- PDFs rendered with WebAssembly can now apply a CSS `filter` to a JPEG image, which the old binary could not decode.
- A render after `dispose()` rejects with "This renderer has been disposed".

#### Migration

```diff
- import { render } from "takumi-pdf/no-init";
- import wasmUrl from "takumi-pdf/wasm-url";
+ import { render } from "takumi-js/wasm/pdf";
+ import wasmUrl from "@takumi-rs/wasm/wasm-url";

- const pdf = await render(<Invoice />, { module: wasmUrl });
+ const pdf = await render(<Invoice />, { module: fetch(wasmUrl) });
```

---
packages:
  takumi-pdf: major
---

# `takumi-pdf` re-exports `takumi-js/pdf` and `takumi-js/wasm/pdf`, and leaves in v4

`takumi-pdf` now re-exports `takumi-js/pdf` on Node.js, Bun, and Deno, and `takumi-js/wasm/pdf` everywhere else, and no longer ships a WebAssembly binary of its own. It stays for v3 and is removed in v4, so import from those entries instead.

- `createRenderer` is the one from `takumi-js`, or `takumi-js/wasm` on WebAssembly. Its `render` writes images, so a PDF from a renderer of your own goes through `render(input, { renderer })`.
- On Node.js and Bun, PDFs render on the `@takumi-rs/core` addon and no longer fall back to WebAssembly when the addon is missing. Import `takumi-js/wasm/pdf` on such a runtime.
- The `takumi-pdf/no-init`, `takumi-pdf/next`, and `takumi-pdf/wasm-url` entries are removed. Pass the binary from `@takumi-rs/wasm/wasm-url` as `module`.
- PDFs rendered with WebAssembly can now apply a CSS `filter` to a JPEG image, which the old binary could not decode.
- A render after `dispose()` rejects with "This renderer has been disposed".

#### Migration

```diff
- import { createRenderer } from "takumi-pdf";
+ import { createRenderer, render } from "takumi-js/pdf";

  using renderer = createRenderer({ fonts: [inter] });
- const pdf = await renderer.render(<Invoice />);
+ const pdf = await render(<Invoice />, { renderer });
```

```diff
- import { render } from "takumi-pdf/no-init";
- import wasmUrl from "takumi-pdf/wasm-url";
+ import { render } from "takumi-js/wasm/pdf";
+ import wasmUrl from "@takumi-rs/wasm/wasm-url";

- const pdf = await render(<Invoice />, { module: wasmUrl });
+ const pdf = await render(<Invoice />, { module: fetch(wasmUrl) });
```

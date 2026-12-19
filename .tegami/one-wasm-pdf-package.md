---
packages:
  takumi-pdf: major
---

# `takumi-pdf` re-exports `takumi-js`, and leaves in v4

`takumi-pdf` now re-exports `takumi-js`, with `renderPdf` as `render` and `measurePdf` as `measure`, and no longer ships a WebAssembly binary of its own. It stays for v3 and is removed in v4, so import `renderPdf` from `takumi-js` instead. A PDF renders on the renderer `takumi-js` renders images on, so the two share registered fonts and caches.

- `PdfRenderer` is removed. `new Renderer({ fonts, cache })` from `takumi-js` creates a renderer of your own, and its `renderPdf` writes PDFs. `registerFont`, `unregisterFont`, `clearFonts`, and `cacheStats` go with it: pass `fonts` to the renderer or to a render, and read `cache.stats()`.
- The `init` default export, `initSync`, and the `takumi-pdf/no-init`, `takumi-pdf/next`, and `takumi-pdf/wasm-url` entries are removed. The export conditions of `takumi-js` pick the backend and load the binary.
- On Node.js and Bun, PDFs render on the `@takumi-rs/core` addon and no longer fall back to WebAssembly when the addon is missing. Run Node.js with `--conditions=browser` on such a runtime.
- PDFs rendered with WebAssembly can now apply a CSS `filter` to a JPEG image, which the old binary could not decode.
- A render after `dispose()` rejects with "This renderer has been disposed".

#### Migration

```diff
- import { PdfRenderer } from "takumi-pdf";
+ import { Renderer } from "takumi-js";

- const renderer = new PdfRenderer({ cache: { maxBytes: 64 * 1024 * 1024 } });
- await renderer.registerFont(font);
- const pdf = await renderer.render(<Invoice />);
- renderer.free();
+ using renderer = new Renderer({ fonts: [font], cache: { maxBytes: 64 * 1024 * 1024 } });
+ const pdf = await renderer.renderPdf(<Invoice />);
```

```diff
- import init, { render } from "takumi-pdf/no-init";
- import wasmUrl from "takumi-pdf/wasm-url";
- await init({ module_or_path: wasmUrl });
- const pdf = await render(<Invoice />);
+ import { renderPdf } from "takumi-js";
+ const pdf = await renderPdf(<Invoice />);
```

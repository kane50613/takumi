---
packages:
  takumi-js: major
---

# PDFs and paint trees come from `takumi-js/pdf`, `takumi-js/wasm/pdf`, and `takumi-js/paint`

`takumi-js` now renders every output. A PDF and an image rendered with the top-level functions share one renderer, so fonts register and glyphs cache once.

- `takumi-js/pdf` renders PDFs on the native addon, on the renderer `takumi-js` renders images on.
- `takumi-js/wasm/pdf` renders PDFs with WebAssembly, on the renderer `takumi-js/wasm` renders images on.
- `takumi-js/paint` returns paint trees with WebAssembly, on the renderer `takumi-js/wasm` renders images on.

Each entry exports the API `takumi-pdf` or `takumi-paint` did: `render` and `measure`, or `paint`, plus `createRenderer`, `cache`, and the page counters. On WebAssembly, the PDF and paint code ship as chunks of the binary, fetched the first time you render a PDF or paint a tree, so an app that only renders images never loads them.

```tsx
import { render as renderImage } from "takumi-js";
import { render as renderPdf } from "takumi-js/pdf";

const png = await renderImage(<Card />, { width: 1200, height: 630 });
const pdf = await renderPdf(<Invoice />, { size: "a4" });
```

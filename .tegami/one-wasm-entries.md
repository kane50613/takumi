---
packages:
  takumi-js: major
---

# `takumi-js` renders PDFs with `renderPdf` and paint trees with `paint`

`takumi-js` now renders every output. `renderPdf` and `measurePdf` write and measure PDFs, and `paint` returns a paint tree, on the renderer `render` shares, so fonts register and glyphs cache once. A `Renderer` has the same three as methods. PDFs render on the native binding in Node.js, Bun, and Deno, and with WebAssembly under the `workerd` and `browser` conditions. Paint trees always come from WebAssembly, so painting needs `@takumi-rs/wasm` installed.

Each output's code loads the first time you call its function, and a bundle that never imports `renderPdf`, `measurePdf`, or `paint` leaves their JavaScript out. Wrangler, plain Vite, and Nitro still copy the PDF and paint chunks of the WebAssembly binary into an image-only output, though it never loads them.

```tsx
import { paint, render, Renderer, renderPdf } from "takumi-js";

const png = await render(<Card />, { width: 1200, height: 630 });
const pdf = await renderPdf(<Invoice />, { size: "a4" });
const tree = await paint(<Card />, { width: 1200, height: 630 });

using renderer = new Renderer({ fonts: [inter] });
const own = await renderer.renderPdf(<Invoice />);
```

The PDF options are `RenderPdfOptions` and `MeasurePdfOptions`. The paint tree's `TextNode` and `ImageNode` are `PaintTextNode` and `PaintImageNode`, since `TextNode` and `ImageNode` already name the deprecated v2 node types.

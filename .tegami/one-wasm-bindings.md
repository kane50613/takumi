---
packages:
  "@takumi-rs/wasm": major
  "@takumi-rs/core": minor
---

# One WebAssembly binary renders images, SVG, PDFs, and paint trees

`@takumi-rs/wasm` ships one core binary and four chunks, `takumi_wasm_raster.wasm`, `takumi_wasm_svg.wasm`, `takumi_wasm_pdf.wasm`, and `takumi_wasm_paint.wasm`. A render loads a chunk the first time it writes that output, so a bundle that only renders images never fetches the PDF or paint code, and one that only writes PDFs never fetches the image drawing code.

- `@takumi-rs/wasm/pdf` exports `renderPdf(renderer, input, options)` and `measurePdf`, and `@takumi-rs/wasm/paint` exports `paint(renderer, input, options)`, over a `Renderer` from `@takumi-rs/wasm`.
- `@takumi-rs/wasm/chunks/raster`, `/chunks/svg`, `/chunks/pdf`, and `/chunks/paint` resolve each chunk for the runtime, as `@takumi-rs/wasm/auto` does for the core binary. `loadChunk(chunk, source)` loads one yourself when you initialize the binary by hand.
- On Node.js and Bun, a chunk also loads synchronously the first time it is needed. Elsewhere, a render that reaches a chunk before it loaded throws an error naming the chunk.
- `@takumi-rs/core` exports `renderPdf` and `measurePdf` over its `Renderer`.

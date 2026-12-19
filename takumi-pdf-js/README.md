<div align="center">
  <img src="https://takumi.kane.tw/logo.svg" alt="Takumi" width="64" />

# takumi-pdf

**Render paged PDFs from JSX, HTML, and CSS. No headless browser.**

[PDF documentation](https://takumi.kane.tw/docs/pdf) · [Playground](https://takumi.kane.tw/playground)

</div>

`takumi-pdf` re-exports the PDF entries of [`takumi-js`](https://www.npmjs.com/package/takumi-js): `takumi-js/pdf` on Node.js, Bun, and Deno, which renders on the native addon, and `takumi-js/wasm/pdf` everywhere else. Install `takumi-js` and import from those entries instead. They render on the same renderer as images, so a PDF and an image share registered fonts and caches.

```diff
- import { render } from "takumi-pdf";
+ import { render } from "takumi-js/pdf";
```

See [Runtimes & frameworks](https://takumi.kane.tw/docs/pdf/runtimes) for the entry each runtime takes.

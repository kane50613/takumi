<div align="center">
  <img src="https://takumi.kane.tw/logo.svg" alt="Takumi" width="64" />

# takumi-pdf

**Render paged PDFs from JSX, HTML, and CSS. No headless browser.**

[PDF documentation](https://takumi.kane.tw/docs/pdf) · [Playground](https://takumi.kane.tw/playground)

</div>

`takumi-pdf` re-exports [`takumi-js`](https://www.npmjs.com/package/takumi-js), with `renderPdf` as `render` and `measurePdf` as `measure`. It stays for v3 and is removed in v4. Install `takumi-js` and import `renderPdf` from it instead. A PDF renders on the same renderer as images, so the two share registered fonts and caches.

```diff
- import { render } from "takumi-pdf";
+ import { renderPdf } from "takumi-js";
```

`takumi-js` renders on the native addon in Node.js, Bun, and Deno, and with WebAssembly under the `workerd` and `browser` export conditions. See [Runtimes & frameworks](https://takumi.kane.tw/docs/pdf/runtimes).

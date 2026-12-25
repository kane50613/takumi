<div align="center">
  <img src="https://takumi.kane.tw/logo.svg" alt="Takumi" width="64" />

# takumi-pdf

**Render paged PDFs from JSX, HTML, and CSS. No headless browser.**

[PDF documentation](https://takumi.kane.tw/docs/pdf) · [Playground](https://takumi.kane.tw/playground)

</div>

`takumi-pdf` is Takumi's package for documents such as invoices, reports, tickets, and certificates. Style them with CSS or Tailwind. The output is vector PDF with selectable text and embedded subset fonts.

Takumi's packages share one layout engine, with text and inline layout ported from Chromium. `takumi-pdf` runs it with a PDF writer, on worker threads in Node.js and Bun, and as WebAssembly in Deno, Cloudflare Workers, and browsers. It does not start a browser process. For images, use [`takumi-js`](https://www.npmjs.com/package/takumi-js).

## Install

```bash
npm install takumi-pdf @takumi-rs/helpers
# or
bun add takumi-pdf @takumi-rs/helpers
```

## Render a document

`@takumi-rs/helpers` provides `googleFonts()` here. Save this as `invoice.tsx` and run `bun invoice.tsx`.

```tsx
import { writeFile } from "node:fs/promises";
import { googleFonts } from "@takumi-rs/helpers";
import { render } from "takumi-pdf";
import { PageNumber, TotalPages } from "takumi-pdf/primitives";

const pdf = await render(
  <main tw="flex flex-col gap-4">
    <h1 tw="text-2xl font-bold">Invoice INV-2026-001</h1>
    <div tw="flex justify-between border-t border-gray-200 pt-2 font-bold">
      <span>Total</span>
      <span>$1,250.00</span>
    </div>
  </main>,
  {
    size: "a4",
    fonts: await googleFonts(["Inter"]),
    footer: (
      <div tw="flex w-full justify-center text-[10px] text-gray-500">
        Page <PageNumber /> of <TotalPages />
      </div>
    ),
  },
);

await writeFile("invoice.pdf", pdf);
```

`render()` returns `Promise<Uint8Array>`. Paged output defaults to A4, and `margin` defaults to `"auto"` on all sides. Without headers or footers, margins are 37.8px. Top and bottom margins can expand to fit header or footer bands. Content flows across pages automatically.

## Choose the next guide

| Task                                                | Guide                                                                                                                                         |
| --------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| Set page size, margins, and runtime imports         | [PDF getting started](https://takumi.kane.tw/docs/pdf)                                                                                        |
| Control page breaks and keep content together       | [Pagination](https://takumi.kane.tw/docs/pdf/pagination)                                                                                      |
| Reserve space for repeated headers and page numbers | [Headers and footers](https://takumi.kane.tw/docs/pdf/headers)                                                                                |
| Create a certificate, ticket, or receipt            | [Single-page output](https://takumi.kane.tw/docs/pdf/viewport)                                                                                |
| Load fonts and remote image bytes                   | [Fonts and images](https://takumi.kane.tw/docs/pdf/assets)                                                                                    |
| Add hyperlinks, bookmarks, and a table of contents  | [Links and metadata](https://takumi.kane.tw/docs/pdf/links)                                                                                   |
| Configure archival or accessible output             | [PDF/A and PDF/UA](https://takumi.kane.tw/docs/pdf/conformance)                                                                               |
| Embed invoice XML or another file                   | [Attachments](https://takumi.kane.tw/docs/pdf/attachments)                                                                                    |
| Replace a browser or document renderer              | [From Puppeteer](https://takumi.kane.tw/docs/pdf/migration/puppeteer) · [From react-pdf](https://takumi.kane.tw/docs/pdf/migration/react-pdf) |

## Before using an existing template

- **Fonts.** Takumi does not read system fonts. Register fonts that cover your text.
- **Images.** Call `prepare` to download the images a document draws, or pass their bytes through `images`.
- **Page geometry.** Use `size`, `landscape`, and `margin`, or an `@page` rule, which wins over them.
- **Effects.** PDF output rejects CSS `filter: blur()` and `drop-shadow()`, and it does not draw `backdrop-filter`. Prepare those effects as images before rendering.
- **Validation.** Tagged PDF is enabled by default. Choose the conformance options your document needs and validate the result.

See the [PDF renderer comparison](https://takumi.kane.tw/docs/pdf/comparison) for recorded benchmarks and rendering differences. Runnable examples cover [invoices and receipts](https://github.com/kane50613/takumi/tree/master/example/generate-invoice) and [Factur-X invoices](https://github.com/kane50613/takumi/tree/master/example/e-invoice).

## License

MIT or Apache-2.0

Bundled third-party code is listed in the [third-party notices](https://github.com/kane50613/takumi/blob/master/THIRD-PARTY-NOTICES.md).

<div align="center">
  <img src="https://takumi.kane.tw/logo.svg" alt="Takumi" width="64" />

# takumi-pdf

**Render paged PDFs from JSX, HTML, and CSS. No headless browser.**

[PDF documentation](https://takumi.kane.tw/docs/pdf) · [Playground](https://takumi.kane.tw/playground)

</div>

`takumi-pdf` renders invoices, reports, tickets, and certificates from JSX, HTML strings, or node trees into vector PDF with selectable text and embedded subset fonts. It runs on worker threads in Node.js and Bun, and with WebAssembly in Cloudflare Workers, Deno, and browsers. Use [`@takumi-rs/cli`](https://www.npmjs.com/package/@takumi-rs/cli) to render HTML files or URLs from the command line, and [`takumi-js`](https://www.npmjs.com/package/takumi-js) for images in JavaScript.

## Install

```bash
npm install takumi-pdf @takumi-rs/helpers react
```

## Render a document

```tsx
import { writeFile } from "node:fs/promises";
import { googleFonts } from "@takumi-rs/helpers";
import { PageNumber, render, TotalPages } from "takumi-pdf";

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
    margin: "2cm",
    lang: "en",
    outline: true,
    metadata: { title: "Invoice INV-2026-001", authors: ["Acme Corp"] },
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

`render()` returns `Promise<Uint8Array>`. Return it directly from a route with `new Response(pdf, { headers: { "content-type": "application/pdf" } })`.

`size` takes preset names (`"a4"`, `"letter"`, `"legal"`, and others), CSS strings, or `{ width, height }`. `margin` takes CSS length strings (`"2cm"`, `"1cm 2cm"`, `"auto"`), pixel numbers, or per-side objects. Use `landscape: true` to swap width and height, and `outline: true` for heading bookmarks.

## PDF/A, attachments, and reusable renderers

```tsx
import { PdfRenderer } from "takumi-pdf";

const renderer = new PdfRenderer();
const pdf = await renderer.render(<h1>Invoice 1042</h1>, {
  size: "letter",
  landscape: true,
  margin: "2cm",
  pdfa: "3b",
  lang: "en",
  metadata: { title: "Invoice 1042", authors: ["Acme Corp"], creationDate: "2026-08-06" },
  attachments: [
    {
      name: "factur-x.xml",
      data: "<rsm:CrossIndustryInvoice />",
      mimeType: "application/xml",
      description: "Factur-X invoice data",
      relationship: "alternative",
    },
  ],
});
```

## Guides

| Task                                               | Guide                                                          |
| -------------------------------------------------- | -------------------------------------------------------------- |
| Page setup, `@page`, and runtimes                  | [PDF getting started](https://takumi.kane.tw/docs/pdf)         |
| Page breaks and repeated table headers             | [Pagination](https://takumi.kane.tw/docs/pdf/pagination)       |
| Repeated headers, footers, and page numbers        | [Headers and footers](https://takumi.kane.tw/docs/pdf/headers) |
| Single-page tickets, certificates, and receipts    | [Single-page output](https://takumi.kane.tw/docs/pdf/viewport) |
| Fonts, remote images (`prepare()`), missing glyphs | [Fonts and images](https://takumi.kane.tw/docs/pdf/assets)     |
| PDF/A, PDF/UA, and attachments                     | [Conformance](https://takumi.kane.tw/docs/pdf/conformance)     |

## Notes

- System fonts are not read. Pass fonts covering every character, or set `uncoveredText`.
- `render()` does not fetch remote images. Call `prepare()` first or pass bytes in `images`.
- CSS `@page` rules override `size`, `landscape`, and `margin`.

## License

MIT or Apache-2.0. See [third-party notices](https://github.com/kane50613/takumi/blob/master/THIRD-PARTY-NOTICES.md).

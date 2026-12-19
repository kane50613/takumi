<div align="center">
  <img src="https://takumi.kane.tw/logo.svg" alt="Takumi" width="64" />

# takumi-js

**Render JSX, HTML, and CSS to images, animations, PDFs, and paint trees. No headless browser.**

[Documentation](https://takumi.kane.tw/docs/) · [Playground](https://takumi.kane.tw/playground)

</div>

`takumi-js` renders PNG, JPEG, WebP, SVG, and animated WebP, APNG, or GIF, writes paged PDFs, and returns paint trees of the laid-out boxes and text. Use it for social cards, banners, charts, invoices, reports, and other generated graphics.

Every output comes from one layout engine, with text and inline layout ported from Chromium, and every function comes from the `takumi-js` import.

## Install

```bash
npm install takumi-js
```

## Render an image

Save this as `image.tsx` and run `bun image.tsx`. In Node.js, compile the JSX first.

```tsx
import { render } from "takumi-js";
import { writeFile } from "node:fs/promises";

const png = await render(
  <div tw="w-full h-full flex items-center justify-center bg-linear-to-b from-blue-100 to-red-50">
    <h1 tw="text-6xl font-bold">Hello from Takumi</h1>
  </div>,
  { width: 1200, height: 630 },
);

await writeFile("output.png", png);
```

`render()` also accepts an HTML string or a Takumi node tree. It returns PNG bytes unless you set `format`.

Takumi never reads system fonts. A built-in Geist font covers Latin text. Load fonts for other scripts through the `fonts` option.

## Serve an image

`ImageResponse` extends the web `Response`, so any runtime with `Request` and `Response` can return it. Its API matches `next/og`.

```tsx
import { ImageResponse } from "takumi-js";

export function GET() {
  return new ImageResponse(<div tw="w-full h-full flex items-center justify-center">Hello</div>, {
    width: 1200,
    height: 630,
  });
}
```

## Other outputs

| Function                                                               | Returns                                    |
| :--------------------------------------------------------------------- | :----------------------------------------- |
| [`render()`](https://takumi.kane.tw/docs/formats)                      | PNG, JPEG, WebP, ICO, or raw RGBA bytes    |
| [`render()`](https://takumi.kane.tw/docs/formats) with `format: "svg"` | An SVG document string                     |
| [`renderAnimation()`](https://takumi.kane.tw/docs/animation)           | Animated WebP, APNG, or GIF bytes          |
| [`measure()`](https://takumi.kane.tw/docs/reference/measure)           | The laid-out node tree, without drawing it |
| [`renderPdf()`](https://takumi.kane.tw/docs/pdf)                       | Paged PDF bytes with selectable text       |
| [`paint()`](https://takumi.kane.tw/docs/paint)                         | A paint tree to draw with your own API     |

A bundle that never imports `renderPdf` or `paint` leaves their code out.

## Runtimes

You import `takumi-js` everywhere, and the export conditions your bundler or runtime sets pick the binding:

| Condition            | Binding                                                                        | Runtimes                     |
| :------------------- | :----------------------------------------------------------------------------- | :--------------------------- |
| `workerd`, `browser` | WebAssembly [`@takumi-rs/wasm`](https://www.npmjs.com/package/@takumi-rs/wasm) | Cloudflare Workers, browsers |
| any other            | native [`@takumi-rs/core`](https://www.npmjs.com/package/@takumi-rs/core)      | Node.js, Bun, Deno           |

Install `@takumi-rs/wasm` beside `takumi-js` for a WebAssembly build, and for `paint()`, which runs on WebAssembly on every runtime. To render with the other binding, add its condition to your bundler's `resolve.conditions`, or run Node.js with `--conditions=browser`.

`new Renderer({ fonts, cache })` makes a renderer with its own fonts, cache, and memory. It loads nothing until its first render.

## Migrate from another renderer

- **`satori`:** replace `satori()` with `render()` and `format: "svg"`, or call `render()` for image bytes. See the [Satori comparison](https://takumi.kane.tw/docs/migration/satori).
- **`next/og`:** change the `ImageResponse` import. Keep explicit Flexbox styles, because a bare `<div>` defaults to block layout. See the [`next/og` migration guide](https://takumi.kane.tw/docs/migration/satori#migrate-from-nextog).
- **Puppeteer screenshots:** pass JSX or HTML to `render()`. Scripts do not run, and Takumi supports less CSS than Chrome.

## License

MIT or Apache-2.0

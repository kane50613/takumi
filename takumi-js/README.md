<div align="center">
  <img src="https://takumi.kane.tw/logo.svg" alt="Takumi" width="64" />

# takumi-js

**Render JSX, HTML, and CSS to images and animations. No headless browser.**

[Documentation](https://takumi.kane.tw/docs/) · [Supported CSS](https://github.com/kane50613/takumi/blob/master/CSS.md) · [Playground](https://takumi.kane.tw/playground)

</div>

`takumi-js` renders PNG, JPEG, WebP, ICO, raw RGBA, SVG, and animated WebP, APNG, or GIF from JSX, HTML strings, or node trees. Use [`@takumi-rs/cli`](https://www.npmjs.com/package/@takumi-rs/cli) to render HTML files, SVGs, or URLs from the command line, [`takumi-pdf`](https://www.npmjs.com/package/takumi-pdf) for PDFs, and [`takumi-paint`](https://www.npmjs.com/package/takumi-paint) for paint trees.

## Install

```bash
npm install takumi-js react
```

Only JSX needs `react`. HTML strings and node trees work without it.

## Render an image

```tsx
import { writeFile } from "node:fs/promises";
import { render } from "takumi-js";

const png = await render(
  <div tw="w-full h-full flex items-center justify-center bg-linear-to-b from-blue-100 to-red-50">
    <h1 tw="text-6xl font-bold">Hello from Takumi</h1>
  </div>,
  { width: 1200, height: 630 },
);

await writeFile("output.png", png);
```

`render()` returns `Promise<Uint8Array>` as PNG by default. Omit `width` or `height` to size to content.

| Option                                   | Use                                                                                        |
| :--------------------------------------- | :----------------------------------------------------------------------------------------- |
| `format`, `quality`, `devicePixelRatio`  | `"png" \| "jpeg" \| "webp" \| "ico" \| "raw"`, lossy quality, retina scale                 |
| `css`, `colorScheme`, `timeMs`, `signal` | Stylesheets, `"dark"`/`"light"`, CSS animation timestamp, `AbortSignal`                    |
| `fonts`                                  | Local buffers, URLs, or `await googleFonts(["Playfair Display"])` from `takumi-js/helpers` |
| `images`                                 | `[{ src, data }]` for local files, or `{ allowUrl: (url) => boolean, throwOnError }`       |
| `emoji`                                  | `"twemoji"` (default) or `false`                                                           |

System fonts are never read. Built-in Geist covers Latin text only.

## Serve an image

`ImageResponse` extends `Response` with all `render()` options plus `headers`, `status`, `onError`, and `response.ready`.

```tsx
import { ImageResponse } from "takumi-js";

export async function GET() {
  const response = new ImageResponse(
    <div tw="w-full h-full flex items-center justify-center">Hello</div>,
    { width: 1200, height: 630, headers: { "Cache-Control": "public, max-age=86400" } },
  );

  try {
    await response.ready;
    return response;
  } catch {
    return new Response("Render failed", { status: 500 });
  }
}
```

## Other outputs and caching

```tsx
import { measure, render, renderAnimation, renderSvg } from "takumi-js";
import { Renderer } from "takumi-js/node"; // or "takumi-js/wasm" on Workers, Edge, Deno, browsers

const svg = await renderSvg(<div tw="p-4">Hello</div>, { width: 800, height: 400 });
const { width, height } = await measure(<p tw="text-xl">Hello</p>, { width: 600 });
const webp = await renderAnimation({
  width: 600,
  height: 400,
  fps: 30,
  format: "webp",
  scenes: [{ node: <div tw="w-full h-full bg-blue-500" />, durationMs: 1000 }],
});

const renderer = new Renderer({ cache: { maxBytes: 128 * 1024 * 1024 } });
const card = await render(<div tw="p-8">Cached</div>, { width: 1200, height: 630, renderer });
```

`renderAnimation()` takes one options object, not `(scenes, options)`. Pass fonts to `render()` or `renderer.registerFont()`, not to `new Renderer()`.

## Runtimes

`takumi-js` picks a binding from your runtime's import conditions:

- **Node.js and Bun:** the native [`@takumi-rs/core`](https://www.npmjs.com/package/@takumi-rs/core) binding (pass `module` for WebAssembly).
- **Cloudflare Workers, Vercel Edge, Deno, and browsers:** the WebAssembly [`@takumi-rs/wasm`](https://www.npmjs.com/package/@takumi-rs/wasm) binding.

## Migrate from another renderer

- **`satori`:** replace `satori()` with `renderSvg()`, or call `render()` for image bytes. See the [Satori comparison](https://takumi.kane.tw/docs/migration/satori).
- **`next/og`:** change the `ImageResponse` import. Keep explicit Flexbox styles, because a bare `<div>` defaults to block layout. See the [`next/og` migration guide](https://takumi.kane.tw/docs/migration/satori#migrate-from-nextog).
- **Puppeteer screenshots:** pass JSX or HTML to `render()`. Scripts do not run, and Takumi supports less CSS than Chrome.

## License

MIT or Apache-2.0

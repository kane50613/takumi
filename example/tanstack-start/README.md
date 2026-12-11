# Generate images and PDFs in TanStack Start

TanStack Start server routes that return a 1200 × 630 WebP card with `ImageResponse` from `takumi-js`, and an A4 invoice with `takumi-pdf`. The dev server runs the routes in the Cloudflare Workers runtime through the Cloudflare Vite plugin.

## Run

Build the [image example packages](../README.md#image-examples) and the [PDF example packages](../README.md#pdf-examples) first. Then start the dev server with [portless](https://github.com/vercel-labs/portless):

```bash
cd example/tanstack-start
bunx portless run --name takumi-tanstack bunx vite dev
```

Open these routes:

- `https://takumi-tanstack.localhost/` renders the card. Its title shows the request's host.
- `https://takumi-tanstack.localhost/invoice.pdf` renders the invoice.

## Notes

- The card route is [`src/routes/index.tsx`](./src/routes/index.tsx), and the invoice route is [`src/routes/invoice[.]pdf.tsx`](./src/routes/invoice[.]pdf.tsx).
- Both routes load the full Geist from `takumi.kane.tw`, so names outside basic Latin still render. Rendering needs network access for the font and for any emoji, which come from Twemoji on jsDelivr.
- `bun run test` builds the app and checks that the server bundle includes the WebAssembly binary and leaves out the native `@takumi-rs/core` binding.

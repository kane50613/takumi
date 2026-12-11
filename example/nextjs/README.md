# Generate images and PDFs in Next.js

App Router routes that return a 1200 × 630 WebP card with `ImageResponse` from `takumi-js`, and an A4 invoice with `takumi-pdf`. The `name` query parameter sets the card's title.

## Run

Build the [image example packages](../README.md#image-examples) and the [PDF example packages](../README.md#pdf-examples) first. Then start Next.js with [portless](https://github.com/vercel-labs/portless):

```bash
cd example/nextjs
bunx portless run --name takumi-nextjs bunx next dev
```

Open these routes:

- `https://takumi-nextjs.localhost/?name=Kane` renders the card on the Node.js runtime.
- `https://takumi-nextjs.localhost/edge?name=Kane` renders the same card on the Edge runtime.
- `https://takumi-nextjs.localhost/invoice.pdf` renders the invoice.

## Notes

- [`app/route.tsx`](./app/route.tsx) sets `runtime = "nodejs"`, so `takumi-js` uses the native binding. [`app/edge/route.tsx`](./app/edge/route.tsx) sets `runtime = "edge"`, so it uses the WebAssembly binding.
- [`app/invoice.pdf/route.tsx`](./app/invoice.pdf/route.tsx) imports `render` from `takumi-pdf/next`, which loads its WebAssembly binary on the Node.js and Edge runtimes.
- [`next.config.ts`](./next.config.ts) lists `@takumi-rs/core` in `serverExternalPackages`. Next.js then loads the native addon from `node_modules` instead of bundling it.
- Every route loads the full Geist from `takumi.kane.tw`, so names outside basic Latin still render. Rendering needs network access for the font and for any emoji, which come from Twemoji on jsDelivr.

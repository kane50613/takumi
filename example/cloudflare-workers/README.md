# Render images on Cloudflare Workers

A Worker that returns a 1200 × 630 card with `ImageResponse` from `takumi-js`. On Workers, `takumi-js` renders with the WebAssembly binding. Try the [deployed example](https://takumi-on-workers-example.kane.tw/).

## Run

Build the [image example packages](../README.md#image-examples) first. Then start the Worker with Vite:

```bash
cd example/cloudflare-workers
bun run dev
```

Open the URL Vite prints. Add `?name=Kane` to change the title.

## Notes

- The request handler is in [`src/index.tsx`](./src/index.tsx).
- The card loads the Takumi logo from `takumi.kane.tw`, so rendering needs network access. Requests share one downloaded copy of the logo.
- Run `bun run cf-typegen` before type checking to generate `.cloudflare/types/index.d.ts`. Vite also generates it during development and builds.
- `bun run test` builds the Worker, previews the build in workerd, and checks that it returns a PNG.

## Deploy

Run `bun run deploy` after signing in with `bunx cf auth login`. Set `worker.domains` in `cloudflare.config.ts` to a domain in your Cloudflare account, or remove it to use a `workers.dev` address.

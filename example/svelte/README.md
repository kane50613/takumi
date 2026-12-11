# Render Svelte components as an image and a PDF

A SvelteKit app with two routes. Each server-renders a Svelte component to HTML. One returns it as a 1200 × 630 image with `ImageResponse` from `takumi-js`, and the other returns an A4 invoice with `takumi-pdf`.

## Run

Build the [image example packages](../README.md#image-examples) and the [PDF example packages](../README.md#pdf-examples) first. Then start SvelteKit with [portless](https://github.com/vercel-labs/portless):

```bash
cd example/svelte
bunx portless run --name takumi-svelte bunx vite dev
```

Open these routes:

- `https://takumi-svelte.localhost/?name=Kane` renders the image.
- `https://takumi-svelte.localhost/invoice.pdf` renders the invoice.

## Notes

- The image route is [`src/routes/+server.ts`](./src/routes/+server.ts). It passes the component's HTML and the compiled Tailwind CSS from `app.css` to `ImageResponse`.
- The invoice route is [`src/routes/invoice.pdf/+server.ts`](./src/routes/invoice.pdf/+server.ts). The component's own `<style>` block travels in its HTML, since it sets `css="injected"`.
- Both routes load the full Geist from `takumi.kane.tw`, and the image route downloads the 🔥 emoji from Twemoji on jsDelivr, so rendering needs network access.
- [`vite.config.ts`](./vite.config.ts) marks `@takumi-rs/core` as an SSR external, so Vite loads the native addon from `node_modules`.

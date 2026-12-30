---
packages:
  takumi-pdf: minor
  "@takumi-rs/core": minor
---

# takumi-pdf renders on worker threads in Node.js and Bun

`takumi-pdf` now renders with `@takumi-rs/core` in Node.js and Bun, so your server keeps answering requests while a PDF renders. Your code stays the same.

```ts
import { render } from "takumi-pdf";

const pdfs = await Promise.all(invoices.map((html) => render(html)));
```

In Next.js, add `takumi-pdf` to `serverExternalPackages`, so a standalone build or a deploy includes the native binary.

Where `@takumi-rs/core` does not load, `takumi-pdf` still renders with WebAssembly and warns once. Browsers, edge runtimes such as Cloudflare Workers, and Deno keep using WebAssembly.

The native binary of `@takumi-rs/core` now holds the PDF renderer too and is about 4% larger to download on Linux x64.

`takumi-pdf` now also builds in a Next.js route with Turbopack, and with esbuild for Node.js. Both failed on the WebAssembly import before.

A CSS `filter` on a JPEG image renders on the native binding. The WebAssembly build still rejects it with `Image could not be decoded`.

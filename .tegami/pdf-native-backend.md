---
packages:
  takumi-pdf: minor
  "@takumi-rs/core": minor
---

# takumi-pdf renders on the native binding in Node.js and Bun

In Node.js and Bun, `takumi-pdf` now uses `@takumi-rs/core` to render PDFs on a thread pool. The JavaScript thread can keep answering requests while a PDF renders. Once the render finishes, the system allocator can reclaim the memory it used.

You can keep using the same API.

```ts
import { render } from "takumi-pdf";

const pdf = await render("<h1>Report</h1>", { outline: true });
```

Where `@takumi-rs/core` has no binary for the platform, `takumi-pdf` falls back to WebAssembly as before. Browsers, Cloudflare Workers, and the other entries keep WebAssembly.

The native binding also decodes JPEG, so a CSS `filter` on a JPEG image now renders there. The WebAssembly build still rejects it with `Image could not be decoded`.

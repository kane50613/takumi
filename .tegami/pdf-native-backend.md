---
packages:
  takumi-pdf: minor
  "@takumi-rs/core": minor
---

# takumi-pdf renders on the native binding in Node.js and Bun

In Node.js and Bun, `takumi-pdf` now renders on `@takumi-rs/core`, the native binding `takumi-js` already uses. A render runs on a thread pool instead of the JavaScript thread, so the server keeps answering requests while a PDF renders, and the memory a render takes goes back to the system when it finishes. WebAssembly memory only grows, so a process that rendered one large PDF held that memory until it exited.

The API and the bytes are the same. Rendering a long report five times in a row in Bun on macOS:

|                                               | WebAssembly | Native   |
| --------------------------------------------- | ----------- | -------- |
| Event loop paused per render, after the first | 125–143 ms  | 1–2 ms   |
| Memory while rendering                        | 124–144 MB  | 59–62 MB |
| Memory once idle                              | 90 MB       | 57 MB    |

Where `@takumi-rs/core` has no binary for the platform, `takumi-pdf` falls back to WebAssembly as before. Browsers, Cloudflare Workers, and the other entries keep WebAssembly.

The native binding also decodes JPEG, so a CSS `filter` on a JPEG image now renders there. The WebAssembly build still rejects it with `Image could not be decoded`.

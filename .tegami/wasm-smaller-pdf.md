---
packages:
  "@takumi-rs/wasm": patch
---

# Shrink the PDF chunk of the WebAssembly package, and deflate its streams with the runtime

The chunk that writes PDFs is 202 KB brotli instead of 304 KB, and the core binary is 24 KB smaller. The WebAssembly package no longer carries a zlib encoder for PDFs: their streams are deflated with `node:zlib` in Node.js, Bun, Deno, and Cloudflare Workers, and with `CompressionStream` in browsers, which also makes PDF renders faster. The pages and text are the same as before, but the bytes differ, since the runtime picks the compression.

The text a reader copies out of a cluster shaped into several glyphs now takes its Unicode decomposition from the runtime's `String.prototype.normalize`, so a runtime whose Unicode data is older than takumi's can decompose a character added since then differently.

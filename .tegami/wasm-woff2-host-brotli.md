---
packages:
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# Decompress WOFF2 fonts with the JavaScript runtime in the WebAssembly packages

The WebAssembly binaries no longer carry a brotli decoder. They decompress WOFF2 fonts with `node:zlib` in Node.js, Bun, Deno, and Cloudflare Workers, and with `DecompressionStream` in browsers. A browser whose `DecompressionStream` lacks brotli, such as Chrome, loads the `brotli` package the first time it reads a WOFF2 file.

A Cloudflare Worker needs `node:zlib` for WOFF2 fonts. Workers provide it by default from compatibility date `2026-08-04`. With an earlier date, add the `nodejs_compat` flag.

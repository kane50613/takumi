---
packages:
  takumi-js: patch
---

# Smaller `takumi-js` bundles

`takumi-js` now loads only the backend functions it calls, so bundlers leave out the rest of `@takumi-rs/wasm` and `@takumi-rs/core`. A Cloudflare Workers bundle that renders PNG carries 2.1 KB less JavaScript after brotli compression.

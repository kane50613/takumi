---
packages:
  takumi-js: major
---

# `@takumi-rs/wasm` is an optional peer of `takumi-js`

`takumi-js` no longer installs `@takumi-rs/wasm`, so a Node.js install skips its 4.4 MB package. A deployment that imports `takumi-js/wasm`, `takumi-js/wasm/response`, `takumi-js/wasm/no-init`, or `takumi-js/wasm-url`, such as a Cloudflare Worker, a browser, or a WebContainer, installs it beside `takumi-js`, at the same version.

#### Migration

```diff
- npm i takumi-js
+ npm i takumi-js @takumi-rs/wasm
```

Only a deployment that imports one of those entries needs the change. Node.js and Bun with the native binding need none.

---
packages:
  takumi-js: major
---

# `@takumi-rs/wasm` is an optional peer of `takumi-js`

`takumi-js` no longer installs `@takumi-rs/wasm`, so a Node.js install skips its 4.4 MB package. A deployment that imports `takumi-js/wasm`, such as a Cloudflare Worker, a browser, or a WebContainer, installs it beside `takumi-js`.

#### Migration

```diff
- npm i takumi-js
+ npm i takumi-js @takumi-rs/wasm
```

Only a deployment that renders with WebAssembly needs the change. Node.js and Bun with the native binding need none.

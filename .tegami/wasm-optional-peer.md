---
packages:
  takumi-js: major
---

# `@takumi-rs/wasm` is an optional peer of `takumi-js`

`takumi-js` no longer installs `@takumi-rs/wasm`, so a Node.js install skips its 4.4 MB package. A deployment that renders with WebAssembly, under the `workerd` or `browser` export condition, installs it beside `takumi-js` at the same version, and so does an app that calls `paint`. Cloudflare Workers, browsers, and WebContainers render with WebAssembly.

#### Migration

```diff
- npm i takumi-js
+ npm i takumi-js @takumi-rs/wasm
```

Node.js and Bun with the native binding need no change unless they paint trees.

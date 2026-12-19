<div align="center">
  <img src="https://takumi.kane.tw/logo.svg" alt="Takumi" width="64" />

# takumi-paint

**Lay out JSX, HTML, and CSS. Get back what to draw instead of pixels.**

[Documentation](https://takumi.kane.tw/docs/paint) · [Reference](https://takumi.kane.tw/docs/paint/reference)

</div>

`takumi-paint` re-exports `takumi-js/paint` from [`takumi-js`](https://www.npmjs.com/package/takumi-js). Install `takumi-js` with `@takumi-rs/wasm` and import from that entry instead. It paints on the same WebAssembly renderer as `takumi-js/wasm`, so a paint tree and an image share registered fonts and caches.

```diff
- import { paint } from "takumi-paint";
+ import { paint } from "takumi-js/paint";
```

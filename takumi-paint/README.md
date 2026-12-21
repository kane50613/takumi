<div align="center">
  <img src="https://takumi.kane.tw/logo.svg" alt="Takumi" width="64" />

# takumi-paint

**Lay out JSX, HTML, and CSS. Get back what to draw instead of pixels.**

[Documentation](https://takumi.kane.tw/docs/paint) · [Reference](https://takumi.kane.tw/docs/paint/reference)

</div>

`takumi-paint` re-exports [`takumi-js`](https://www.npmjs.com/package/takumi-js), and keeps the paint tree's `TextNode` and `ImageNode` under their old names. It stays for v3 and is removed in v4. Install `takumi-js` with `@takumi-rs/wasm` and import `paint` from it instead. A paint tree paints on WebAssembly, with the fonts of the renderer that renders images.

```diff
- import { paint, type TextNode } from "takumi-paint";
+ import { paint, type PaintTextNode } from "takumi-js";
```

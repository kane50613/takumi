---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# The node builders are deprecated, and `html` writes markup without JSX

`container`, `image`, and `text` from `takumi-js/helpers` keep working in v3 and leave in v4. They now return [element trees](https://takumi.kane.tw/docs/reference/render#element-trees), so read `children` and `style` from their result in that form. The other packages no longer export them.

The value helpers `style`, `percentage`, `vw`, `vh`, `em`, `rem`, `fr`, and `rgba` are removed. Write the CSS string they returned, such as `"50%"` for `percentage(50)`.

The new `html` template escapes each interpolated value, as Hono's `html` does, so text from a request cannot add elements. Pass its result to `render` or `ImageResponse` as you would an HTML string.

#### Migration

```diff
- import { container, text } from "takumi-js/helpers";
+ import { html } from "takumi-js";

- const node = container({
-   style: { padding: 32, backgroundColor: "white" },
-   children: [text({ text: title, style: { fontSize: 48 } })],
- });
+ const node = html`<div style="padding: 32px; background-color: white">
+   <div style="font-size: 48px">${title}</div>
+ </div>`;

  await render(node, { width: 1200, height: 630 });
```

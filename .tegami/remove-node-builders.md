---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# The node builders are removed, and `html` writes markup without JSX

`container`, `image`, and `text` are removed, along with the value helpers `style`, `percentage`, `vw`, `vh`, `em`, `rem`, `fr`, and `rgba`. Takumi 3 reads documents as HTML elements and text, so write JSX or HTML instead.

The new `html` template escapes each interpolated value, as Hono's `html` does, so text from a request cannot add elements. Pass its result to `render` or `ImageResponse` as you would an HTML string.

#### Migration

```diff
- import { container, text } from "takumi-js/helpers";
+ import { html } from "takumi-js/helpers";

- const node = container({
-   style: { padding: 32, backgroundColor: "white" },
-   children: [text({ text: title, style: { fontSize: 48 } })],
- });
+ const node = html`<div style="padding: 32px; background-color: white">
+   <div style="font-size: 48px">${title}</div>
+ </div>`;

  await render(node, { width: 1200, height: 630 });
```

Write a length or color as the CSS string the helper returned, such as `"50%"` for `percentage(50)`.

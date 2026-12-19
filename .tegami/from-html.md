---
packages:
  takumi-core: minor
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
---

# `fromHtml` turns HTML into the element tree `render` reads

`takumi-js` and `takumi-js/wasm` export `fromHtml`, which resolves to the element tree an HTML string parses to. Store that tree, edit it, and render it later: it draws the same image as the HTML, since Takumi's own parser builds it. It takes over from `fromHtml` in the v2 `@takumi-rs/helpers/html`.

Markup with several nodes at its top, such as a `<style>` before a `<div>`, resolves to a fragment, `{ children: [...] }`, which an element tree accepts anywhere a child goes.

```ts
import { fromHtml, render } from "takumi-js";

const tree = await fromHtml('<div style="color: red">Hello <b>world</b></div>');
// { tagName: "div", style: "color: red", children: ["Hello ", { tagName: "b", children: ["world"] }] }

const png = await render(tree, { width: 1200, height: 630 });
```

In Rust, `takumi_core::html::ElementTree::from_html` parses the markup and serializes as the same tree. It fails with the new `HtmlError::UnrepresentableName` when a tag or attribute name holds a character an element tree refuses, such as `<div a"b>`.

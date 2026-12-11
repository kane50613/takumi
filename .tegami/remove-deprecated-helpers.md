---
packages:
  takumi-js: major
  "@takumi-rs/helpers": major
---

# Helpers that renderers replaced are removed

A render reads its images, emoji, and font subsets after the cascade, so these helpers are gone:

- `prepareImages()` and `PrepareImagesOptions`. A renderer's `prepare()` fetches the images a document draws.
- `extractEmojis()`. The `emoji` option, or `loadFallbacks: defaultFallbacks()` in `prepare()`, draws emoji as images and keeps them text.
- `subsetFonts()`, `collectCodepoints()`, `LIST_MARKER_CHARACTERS`, and `CodepointSource`. A render loads only the font subsets its text uses.
- `fromHtml()`, with `@takumi-rs/helpers/html` and `takumi-js/helpers/html`. Pass HTML to a renderer, which parses it in Rust.

#### Migration

```diff
- import { fromHtml } from "takumi-js/helpers/html";
- import { prepareImages } from "takumi-js/helpers";
- import { extractEmojis } from "takumi-js/helpers/emoji";
-
- const { node, css } = fromHtml(html);
- const tree = extractEmojis(node, "twemoji");
- const images = await prepareImages({ node: tree });
- const png = await renderer.render(tree, { css, images });
+ import { defaultFallbacks } from "@takumi-rs/core";
+
+ const prepared = await renderer.prepare(html, { loadFallbacks: defaultFallbacks() });
+ const png = await renderer.render(prepared);
```

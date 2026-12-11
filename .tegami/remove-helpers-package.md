---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# The helpers ship with each renderer, and `@takumi-rs/helpers` is no longer published

`@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, and `takumi-paint` now export the node builders, `fromJsx`, `googleFonts`, `fontFromUrl`, `defaultFallbacks`, and the node and style types. Import them from the package you render with, and remove `@takumi-rs/helpers` from your dependencies. `takumi-js/helpers` and `takumi-js/helpers/jsx` keep their exports.

| Before                                                | After                                                                                      |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| `@takumi-rs/helpers`                                  | `@takumi-rs/core`, `@takumi-rs/wasm`, `takumi-pdf`, `takumi-paint`, or `takumi-js/helpers` |
| `@takumi-rs/helpers/jsx`                              | the same packages, or `takumi-js/helpers/jsx`                                              |
| `@takumi-rs/helpers/emoji`, `takumi-js/helpers/emoji` | `EmojiType` from the same packages, or `takumi-js/helpers`                                 |
| `@takumi-rs/helpers/renderer`                         | Not public. The renderers use it internally.                                               |

`fetchOk`, `readBodyLimited`, `defaultMaxFetchBytes`, `isEmojiImageUrl`, and `FetchedImage` are no longer exported.

#### Migration

```diff
- import { container, googleFonts, text } from "@takumi-rs/helpers";
- import { fromJsx } from "@takumi-rs/helpers/jsx";
- import { PdfRenderer } from "takumi-pdf";
+ import { container, fromJsx, googleFonts, PdfRenderer, text } from "takumi-pdf";
```

```diff
- import type { EmojiType } from "takumi-js/helpers/emoji";
+ import type { EmojiType } from "takumi-js/helpers";
```

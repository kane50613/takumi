---
packages:
  takumi-js: major
---

# `takumi-js` exports a small, fixed API, with `Renderer` for a renderer of your own

`takumi-js` now exports a fixed list of names instead of re-exporting the bindings. It exports `render`, `measure`, `renderAnimation`, `renderPdf`, `measurePdf`, `paint`, `Renderer`, `cache`, `ImageResponse`, `html`, `TakumiError`, `fontFromUrl`, `googleFonts`, `defaultFallbacks`, and `Bitmap`, with the option and result types they take. A name off that list is internal to `@takumi-rs/core` and `@takumi-rs/wasm`, which make no compatibility promise.

`new Renderer(options)` creates a renderer with its own fonts, cache, and memory, apart from the one `render` shares. It takes `fonts`, registered on its first render and kept until it is disposed, and `cache`. The constructor loads nothing, so you can create a renderer in a Worker's global scope. Its `render`, `measure`, `renderAnimation`, `renderPdf`, `measurePdf`, and `paint` take the same options as the top-level functions and stay bound when you destructure them. `dispose()`, or the end of a `using` scope, rejects new calls and calls still waiting for initialization. Calls already using the renderer can finish before Takumi releases it. The download store stays one for the whole process, so a renderer's `cache.clear("downloads")` or `cache.configure({ downloads })` reaches every renderer. `ImageResponse` draws on a renderer you pass as `renderer`.

- `renderSvg` is removed. Pass `format: "svg"` to `render`.
- `logger` is removed from `takumi-js`. A render takes `onWarning`, which receives each warning in place of the console.
- A name for 2.x code, such as `fromV2Node`, comes from `takumi-js/helpers` until v4.
- `registerFont` on a `Renderer` is deprecated and leaves in v4. Pass `fonts` to the constructor or to a render.
- The `renderer` render option, the `init` export of `takumi-js/wasm`, and the native `Renderer` of `takumi-js/node` are replaced by `new Renderer()`.
- `fromJsx` and `downloads` are no longer exported. `render` takes JSX directly, and `cache` covers the download store.

#### Migration

```diff
- import { renderSvg, logger } from "takumi-js";
- import { Renderer } from "takumi-js/node";
+ import { render, Renderer } from "takumi-js";

- logger.configure({ handler: report });
- const svg = await renderSvg(<Card />, { width: 1200, height: 630 });
+ const svg = await render(<Card />, { width: 1200, height: 630, format: "svg", onWarning: report });

- const renderer = new Renderer();
- await renderer.registerFont(font);
- const png = await render(<Card />, { renderer });
+ using renderer = new Renderer({ fonts: [font] });
+ const png = await renderer.render(<Card />);
```

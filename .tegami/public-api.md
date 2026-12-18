---
packages:
  takumi-js: major
---

# `takumi-js` exports a small, fixed API, with `createRenderer` for a renderer of your own

`takumi-js` and `takumi-js/wasm` now export a fixed list of names instead of re-exporting the bindings. Both export `render`, `measure`, `renderAnimation`, `createRenderer`, `cache`, `ImageResponse`, `html`, `TakumiError`, `isTakumiError`, `fontFromUrl`, `googleFonts`, `defaultFallbacks`, `fromV2Node`, and `Bitmap`, with the option and result types they take. A name off that list is internal to `@takumi-rs/core` and `@takumi-rs/wasm`, which make no compatibility promise.

`createRenderer(options)` returns a renderer with its own fonts, cache, and memory, apart from the one `render` shares. The download store stays one for the whole process, so a renderer's `cache.clear("downloads")` or `cache.configure({ downloads })` reaches every renderer. It takes `fonts`, registered for good, and `cache`, and on `takumi-js/wasm` the WebAssembly binary as `module`. Its `render`, `measure`, and `renderAnimation` take the same options as the shared ones, and `dispose()`, or a `using` declaration, releases it.

- `renderSvg` is removed. Pass `format: "svg"` to `render`.
- `logger` is removed from `takumi-js`. A render takes `onWarning`, which receives each warning in place of the console.
- The `renderer` render option, the `init` and `Renderer` exports of `takumi-js/wasm`, and the native `Renderer` of `takumi-js/node` are replaced by `createRenderer`.
- `fromJsx` and `downloads` are no longer exported. `render` takes JSX directly, and `cache` covers the download store.

#### Migration

```diff
- import { renderSvg, logger } from "takumi-js";
- import { Renderer } from "takumi-js/node";
+ import { createRenderer, render } from "takumi-js";

- logger.configure({ handler: report });
- const svg = await renderSvg(<Card />, { width: 1200, height: 630 });
+ const svg = await render(<Card />, { width: 1200, height: 630, format: "svg", onWarning: report });

- const renderer = new Renderer();
- await renderer.registerFont(font);
- const png = await render(<Card />, { renderer });
+ using renderer = createRenderer({ fonts: [font] });
+ const png = await renderer.render(<Card />);
```

---
packages:
  takumi-pdf: major
---

# `takumi-pdf` creates a renderer with `createRenderer`, and `PdfRenderer` and `initSync` are removed

`createRenderer(options)` returns `{ render, measure, cache, dispose }`, a renderer with its own fonts, cache, and memory, as `takumi-js` does. It takes `fonts`, registered once the renderer first renders and kept until it is disposed, `cache`, and on `takumi-pdf/no-init` the WebAssembly binary as `module`. `dispose()`, or a `using` declaration, releases it.

- `PdfRenderer` is removed. Its constructor loaded nothing, so a font you passed to `registerFont` moves to the `fonts` option, and `free()` becomes `dispose()`.
- `registerFont`, `unregisterFont`, `clearFonts`, and `cacheStats` are removed. Pass `fonts` to `createRenderer` or to a render, and read `cache.stats()`.
- The `init` default export and `initSync` are removed. `takumi-pdf/no-init` loads the binary from the `module` option of `render`, `measure`, or `createRenderer`.
- `cache` is exported for the renderer `render` and `measure` share, with `configure`, `stats`, and `clear`, and every renderer has the same `cache`.
- The content a render takes is named `RenderInput`, as in `takumi-js` and `takumi-paint`.

#### Migration

```diff
- import { PdfRenderer } from "takumi-pdf";
+ import { createRenderer } from "takumi-pdf";

- const renderer = new PdfRenderer({ cache: { maxBytes: 64 * 1024 * 1024 } });
- await renderer.registerFont(font);
+ using renderer = createRenderer({ fonts: [font], cache: { maxBytes: 64 * 1024 * 1024 } });
  const pdf = await renderer.render(<Invoice />);
- renderer.free();
```

```diff
- import init, { PdfRenderer } from "takumi-pdf/no-init";
- await init({ module_or_path: wasmUrl });
- const pdf = await new PdfRenderer().render(<Invoice />);
+ import { createRenderer } from "takumi-pdf/no-init";
+ using renderer = createRenderer({ module: fetch(wasmUrl) });
+ const pdf = await renderer.render(<Invoice />);
```

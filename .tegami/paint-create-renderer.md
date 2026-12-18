---
packages:
  takumi-paint: major
---

# `takumi-paint` creates a renderer with `createRenderer`, and `Painter` and `initSync` are removed

`createRenderer(options)` returns `{ paint, cache, dispose }`, a renderer with its own fonts, cache, and memory, as `takumi-js` does. It takes `fonts`, registered once the renderer first paints and kept until it is disposed, `cache`, and on `takumi-paint/no-init` the WebAssembly binary as `module`. `dispose()`, or a `using` declaration, releases it.

- `Painter` is removed. Its constructor loaded nothing, so a font you passed to `registerFont` moves to the `fonts` option, and `free()` becomes `dispose()`.
- `registerFont`, `unregisterFont`, `clearFonts`, and `cacheStats` are removed. Pass `fonts` to `createRenderer` or to a paint, and read `cache.stats()`.
- The `init` default export and `initSync` are removed. `takumi-paint/no-init` loads the binary from the `module` option of `paint` or `createRenderer`.
- `cache` is exported for the renderer `paint` shares, with `configure`, `stats`, and `clear`, and every renderer has the same `cache`.
- The content a paint takes is named `RenderInput`, as in `takumi-js` and `takumi-pdf`.

#### Migration

```diff
- import { Painter } from "takumi-paint";
+ import { createRenderer } from "takumi-paint";

- const painter = new Painter({ cache: { maxBytes: 64 * 1024 * 1024 } });
- await painter.registerFont(font);
+ using renderer = createRenderer({ fonts: [font], cache: { maxBytes: 64 * 1024 * 1024 } });
- const tree = await painter.paint(<Card />);
+ const tree = await renderer.paint(<Card />);
- painter.free();
```

```diff
- import init, { Painter } from "takumi-paint/no-init";
- await init({ module_or_path: wasmUrl });
- const tree = await new Painter().paint(<Card />);
+ import { createRenderer } from "takumi-paint/no-init";
+ using renderer = createRenderer({ module: fetch(wasmUrl) });
+ const tree = await renderer.paint(<Card />);
```

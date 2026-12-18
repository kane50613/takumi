---
packages:
  takumi-paint: major
---

# `takumi-paint` re-exports `takumi-js`, and leaves in v4

`takumi-paint` now re-exports `takumi-js` and no longer ships a WebAssembly binary of its own. It keeps the paint tree's `TextNode` and `ImageNode` names, which `takumi-js` exports as `PaintTextNode` and `PaintImageNode`. It stays for v3 and is removed in v4, so import `paint` from `takumi-js` instead. A paint tree paints with WebAssembly, with the fonts of the renderer that renders images.

- `Painter` is removed. `new Renderer({ fonts, cache })` from `takumi-js` creates a renderer of your own, and its `paint` returns a paint tree. `registerFont`, `unregisterFont`, `clearFonts`, and `cacheStats` go with it: pass `fonts` to the renderer or to a paint, and read `cache.stats()`.
- The `init` default export, `initSync`, and the `takumi-paint/no-init`, `takumi-paint/next`, and `takumi-paint/wasm-url` entries are removed. `takumi-js` loads the binary itself.
- A paint after `dispose()` rejects with "This renderer has been disposed".
- The content a paint takes is named `RenderInput`, as in every function of `takumi-js`.

#### Migration

```diff
- import { Painter } from "takumi-paint";
+ import { Renderer } from "takumi-js";

- const painter = new Painter({ cache: { maxBytes: 64 * 1024 * 1024 } });
- await painter.registerFont(font);
- const tree = await painter.paint(<Card />);
- painter.free();
+ using renderer = new Renderer({ fonts: [font], cache: { maxBytes: 64 * 1024 * 1024 } });
+ const tree = await renderer.paint(<Card />);
```

```diff
- import init, { Painter } from "takumi-paint/no-init";
- await init({ module_or_path: wasmUrl });
- const tree = await new Painter().paint(<Card />);
+ import { paint } from "takumi-js";
+ const tree = await paint(<Card />);
```

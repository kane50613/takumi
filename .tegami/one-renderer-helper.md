---
packages:
  "@takumi-rs/helpers": minor
---

# Load fonts and images through a `Renderer`

`@takumi-rs/helpers/renderer` no longer exports `FontRegistry`, `withRenderInput`, `resolveImageLoaders`, `toNativeSource`, and the types that go with them, which were deprecated. Only code that imports these names is affected. A `Renderer` loads fonts and images itself. The `FontLoader` and `ImageLoader` types stay.

#### Migration

```diff
-import { FontRegistry, withRenderInput } from "@takumi-rs/helpers/renderer";
+import { Renderer } from "takumi-js/node";

-const registry = new FontRegistry(backend);
-await withRenderInput(registry, { fonts, images }, node, (options) =>
-  backend.render(node, options),
-);
+await new Renderer().render(node, { fonts, images });
```

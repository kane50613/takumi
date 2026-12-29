---
packages:
  "@takumi-rs/helpers": minor
---

# Remove the deprecated renderer internals

`@takumi-rs/helpers/renderer` no longer exports the deprecated `FontRegistry`, `withRenderInput`, `resolveImageLoaders`, `toNativeSource`, and the types that go with them. Create a `Renderer` from `takumi-js/node` or `takumi-js/wasm` instead, which loads fonts and images itself. The `FontLoader` and `ImageLoader` types stay.

```ts
// Before
import { FontRegistry, withRenderInput } from "@takumi-rs/helpers/renderer";

const registry = new FontRegistry(backend);
await withRenderInput(registry, { fonts, images }, node, (options) =>
  backend.render(node, options),
);

// After
import { Renderer } from "takumi-js/node";

await new Renderer().render(node, { fonts, images });
```

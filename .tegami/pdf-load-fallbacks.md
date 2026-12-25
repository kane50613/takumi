---
packages:
  takumi-pdf: patch
  takumi-paint: patch
---

# `prepare()` in `takumi-pdf` and `takumi-paint` takes `loadFallbacks`

TypeScript now accepts `loadFallbacks` in the options of `prepare()`. It already worked at runtime, so you can draw emoji as images without a color font.

```ts
import { defaultFallbacks, prepare, render } from "takumi-pdf";

const pdf = await render(await prepare("<p>Launch 🚀</p>", { loadFallbacks: defaultFallbacks() }));
```

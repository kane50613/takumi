---
packages:
  takumi-pdf: minor
  takumi-paint: minor
---

# `prepare()` in `takumi-pdf` and `takumi-paint` types `loadFallbacks`

`PrepareOptions` now lists `loadFallbacks`, so a PDF or a paint tree can draw emoji as images without a type error:

```ts
import { defaultFallbacks, PdfRenderer } from "takumi-pdf";

const renderer = new PdfRenderer();
const prepared = await renderer.prepare(<Invoice />, { loadFallbacks: defaultFallbacks() });
const pdf = await renderer.render(prepared);
```

---
packages:
  takumi-pdf: minor
  takumi-paint: minor
---

# `render()` in `takumi-pdf` and `paint()` in `takumi-paint` type `loadFallbacks`

`RenderOptions` in `takumi-pdf` and `PaintOptions` in `takumi-paint` now list `loadFallbacks`, so a PDF or a paint tree can draw emoji as images without a type error:

```ts
import { defaultFallbacks, PdfRenderer } from "takumi-pdf";

const pdf = await new PdfRenderer().render(<Invoice />, { loadFallbacks: defaultFallbacks() });
```

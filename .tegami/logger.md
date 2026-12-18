---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# `logger` takes takumi's warnings, each with a code

`logger.configure({ level, handler })` decides where takumi's warnings go. A handler receives each one in place of the console, with a code such as `missing-glyph`, `image-load-failed`, or `unsupported-css`, and `level: "silent"` stops printing them. One call reaches every takumi package in the process, since each bundles its own copy of the warning code.

```ts
import { logger } from "takumi-js";

logger.configure({
  handler: ({ warning }) => metrics.increment(`takumi.warning.${warning.code}`),
});
```

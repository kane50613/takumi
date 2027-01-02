---
packages:
  takumi-js: minor
---

# Export ImageResponse from takumi-js

`ImageResponse`, `ImageResponseOptions`, and `ImageResponseResult` are now exported directly from `takumi-js`. `takumi-js/response` remains available for existing imports.

```ts
// Before
import { ImageResponse } from "takumi-js/response";

// After
import { ImageResponse } from "takumi-js";
```

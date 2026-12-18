---
packages:
  takumi-js: major
---

# `@takumi-rs/image-response` is no longer published

`@takumi-rs/image-response` re-exported `ImageResponse` from `takumi-js/response` and has been deprecated since v2. Version 3 stops releasing it. Import `ImageResponse` from `takumi-js/response` and replace the dependency with `takumi-js`.

#### Migration

```diff
- import { ImageResponse } from "@takumi-rs/image-response";
+ import { ImageResponse } from "takumi-js/response";
```

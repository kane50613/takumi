---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# Errors are a `TakumiError` with a code

Every error takumi throws on purpose is now a `TakumiError` whose `code` says what went wrong: `invalid-input`, `font`, `image`, `encode`, or `internal`, beside the `warnings` of a `strict` render. The error the binding threw is its `cause`. An aborted render still rejects with the platform's `AbortError`.

```ts
import { isTakumiError, render } from "takumi-js";

try {
  await render(node, { width: 0, height: 0 });
} catch (error) {
  if (isTakumiError(error) && error.code === "invalid-input") {
    // The canvas has no size.
  }
}
```

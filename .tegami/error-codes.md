---
packages:
  takumi-js: minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
---

# Errors are a `TakumiError` with a code

A render, read, or font registration that the engine fails now rejects with a `TakumiError` whose `code` says what went wrong: `invalid-input`, `font`, `image`, `encode`, or `internal`. The error the binding threw is its `cause`. A `strict` render still fails with the `warnings` code. An aborted render still rejects with the platform's `AbortError`, and a failed download or an argument of the wrong type still throws a plain `Error` or `TypeError`.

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

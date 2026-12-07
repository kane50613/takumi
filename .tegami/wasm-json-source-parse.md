---
packages:
  "@takumi-rs/wasm": patch
---

# A `{ json }` source reports a syntax error as the browser does

`@takumi-rs/wasm` reads the text of a `{ json }` source with `JSON.parse`, which drops the bundled JSON parser and makes the package about 56 KB smaller. Text that is not valid JSON now fails with the engine's own `SyntaxError` message instead of one that names a line and column.

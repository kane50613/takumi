---
packages:
  "@takumi-rs/wasm": patch
---

# A `{ json }` source reads as `JSON.parse` reads it, and the package is about 56 KB smaller

Text that is not valid JSON now fails with the `SyntaxError` that `JSON.parse` throws, instead of an error that names a line and column. A key written twice in one object now keeps its last value, as it already did for a source passed as an object, where `@takumi-rs/core` still passes both declarations to the cascade.

```json
{ "type": "container", "style": { "width": "10px !important", "width": "20px" } }
```

Before, this box was 10px wide. Now it is 20px wide. Write each property once to get the same result from both packages.

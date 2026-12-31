---
packages:
  "@takumi-rs/bindings-js": patch
  "@takumi-rs/image-response": patch
  takumi-js: patch
  takumi-pdf: patch
  takumi-paint: patch
---

# Bytes passed as the document throw an error

A `Buffer` or `Uint8Array` was drawn as its byte values, and an `ArrayBuffer` as `[object ArrayBuffer]`. All three now throw a `TypeError` that says to decode the bytes first.

```ts
const html = await readFile("card.html");

// Before: draws "60100105118…". After: throws a TypeError
await render(html);

// Decode the bytes first
await render(html.toString("utf8"));
```

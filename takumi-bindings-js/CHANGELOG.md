## @takumi-rs/bindings-js@0.0.15

### Bytes passed as the document throw an error

A `Buffer` or `Uint8Array` was drawn as its byte values, and an `ArrayBuffer` as `[object ArrayBuffer]`. All three now throw a `TypeError` that says to decode the bytes first.

```ts
const html = await readFile("card.html");

// Before: draws "60100105118…". After: throws a TypeError
await render(html);

// Decode the bytes first
await render(html.toString("utf8"));
```

### Projects with `skipLibCheck: false` type check again

`takumi-paint` and `takumi-js/wasm` under `nodenext` no longer get type errors from the published declarations, and `@takumi-rs/helpers` no longer needs `@types/node`.

## @takumi-rs/bindings-js@0.0.8

### A misspelled option prints a warning

`render`, `measure`, `renderSvg`, `renderAnimation` and `ImageResponse` now warn about an option they do not have, such as `heigth`, and suggest the name you likely meant.

### A failed download says which URL it was

An error such as `fetch failed` now ends with `fetching <url>`, and `error.cause` holds the original error. The cause is not redacted, so it can still carry credentials. This covers images, fonts and font stylesheets. Errors and warnings leave out the credentials in a URL and cut a `data:` URL short.

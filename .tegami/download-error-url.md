---
packages:
  "@takumi-rs/helpers": patch
  "@takumi-rs/bindings-js": patch
---

# A failed download says which URL it was

An error such as `fetch failed` now ends with `fetching <url>`, and `error.cause` holds the original error. The cause is not redacted, so it can still carry credentials. This covers images, fonts and font stylesheets. Errors and warnings leave out the credentials in a URL and cut a `data:` URL short.

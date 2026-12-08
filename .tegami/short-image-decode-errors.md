---
packages:
  takumi-core: patch
---

# Image decode errors name the failure kind

An image that fails to decode now reports its format and one of four kinds: malformed data, data that ends early, an image too large, or an unsupported feature. The decoder's own wording is gone, so the WebAssembly package no longer ships it. `ImageError::decode_failure` returns the kind as a `DecodeFailure` for callers that match on it.

```text
// Before
PNG decoding failed: IDAT or fdAT chunk is missing.
// After
PNG decoding failed: the data is malformed
```

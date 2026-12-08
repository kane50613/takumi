---
packages:
  takumi-core: patch
---

# Image decode errors name the failure kind

A PNG, JPEG, GIF, or WebP that fails to decode now reports its format and one of four kinds: malformed data, data that ends early, an image too large, or an unsupported feature. The decoder's own wording is gone, so the WebAssembly package no longer ships it.

```text
// Before
PNG decoding failed: IDAT or fdAT chunk is missing.
// After
PNG decoding failed: the data is malformed
```

`ImageError::decode_failure` returns the kind when the decoder classified the failure, and `None` otherwise:

```rust
if let Some(DecodeFailure::Truncated) = error.decode_failure() {
  // Fetch the rest of the file and try again.
}
```

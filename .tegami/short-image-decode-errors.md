---
packages:
  takumi-core: patch
---

# Image decode errors name the failure kind

When the PNG, JPEG, GIF, or WebP decoder rejects an image's data, the error now names the format and one of four kinds: malformed data, data that ends early, an image too large, or an unsupported feature. The decoder's own wording is gone, so the WebAssembly package no longer ships it.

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

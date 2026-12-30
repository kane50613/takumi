---
packages:
  takumi-core: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi-pdf: minor
---

# `SvgImageData::Encoded` holds an `EncodedBitmap`

In the `takumi-core` crate, `SvgImageData::Encoded` now holds the format and size of an embedded picture together with its file. Read the file with `bytes()`.

Before

```rust
if let SvgImageData::Encoded(bytes) = data {
    read(bytes.as_slice());
}
```

After

```rust
if let SvgImageData::Encoded(image) = data {
    read(image.bytes());
}
```

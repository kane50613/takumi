---
packages:
  takumi-core: minor
---

# `png_encoder` writes whole PNG files

`PngWriter` writes the header, the palette and the image data, and `PngEncoding::encode` returns the bytes without a `Result`. `PngEncoding::write`, `write_image_data` and `Pixels::color_type` are gone, so the module no longer needs the `png` crate from its callers.

```rust
// Before
let mut encoder = png::Encoder::new(&mut file, width, height);
encoder.set_color(pixels.color_type());
let mut writer = encoder.write_header()?;
PngEncoding::for_pixels(pixels).write(&mut writer, pixels, None)?;
writer.finish()?;

// After
let mut writer = PngWriter::new(&mut file, width, height, pixels)?;
let data = PngEncoding::for_pixels(pixels).encode(pixels);
writer.image_data(&data, None)?;
writer.finish()?;
```

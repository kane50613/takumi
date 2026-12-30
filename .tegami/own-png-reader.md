---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-pdf: patch
  takumi: patch
  "@takumi-rs/core": patch
  "@takumi-rs/wasm": patch
  takumi-js: patch
---

# The WASM build is smaller without the `png` crate

Takumi now reads and writes PNG files with its own code. The `@takumi-rs/wasm` file is about 22 KB smaller after Brotli compression, and most PNG images decode faster. Images draw the same pixels, and exported files keep the same bytes.

In `takumi-core`, `PngWriter` replaces `PngEncoding::write` and `png_encoder::write_image_data`, and `Pixels::color_type` returns `png_reader::ColorType`.

#### Migration

```diff
- let mut encoder = png::Encoder::new(&mut out, width, height);
- encoder.set_color(pixels.color_type());
- let mut writer = encoder.write_header()?;
- PngEncoding::for_pixels(pixels).write(&mut writer, pixels, None)?;
+ let mut writer = PngWriter::new(&mut out, pixels)?;
+ let data = PngEncoding::for_pixels(pixels).encode(pixels)?;
+ writer.image_data(&data, None)?;
+ writer.finish()?;
```

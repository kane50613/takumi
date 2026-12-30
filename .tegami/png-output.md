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

# Cards are written to PNG faster

A 1200 × 630 card of text and flat colors now renders to PNG in about a quarter less time, and its file is about 2% smaller. A page that shows a photo takes about as long as before. The pixels are the same, but the bytes of a file can change.

Takumi now reads and writes PNG with its own code instead of the `png` crate.

#### Migration

In `takumi-core`, `PngWriter` replaces `PngEncoding::write` and `png_encoder::write_image_data`. `PngEncoding::encode` returns `Vec<u8>` instead of `io::Result<Vec<u8>>`, and `Pixels::color_type` returns `png_reader::ColorType`.

```diff
- let mut encoder = png::Encoder::new(&mut out, width, height);
- encoder.set_color(pixels.color_type());
- let mut writer = encoder.write_header()?;
- PngEncoding::for_pixels(pixels).write(&mut writer, pixels, None)?;
+ let mut writer = PngWriter::new(&mut out, pixels)?;
+ let data = PngEncoding::for_pixels(pixels).encode(pixels);
+ writer.image_data(&data, None)?;
+ writer.finish()?;
```

---
packages:
  "@takumi-rs/wasm": minor
  takumi-core: major
---

# Deflate PNG output with the JavaScript runtime in the WebAssembly package

`@takumi-rs/wasm` no longer carries a zlib encoder. PNG, APNG, and ICO output, and the PNG images an SVG embeds, are deflated with `node:zlib` in Node.js, Bun, Deno, and Cloudflare Workers, and with `CompressionStream` in browsers. The pixels are the same as before, but the bytes differ, since the runtime picks the compression and takumi picks each row's filter as libpng does.

In the `takumi-core` crate, the new `zlib` feature, on by default, holds the zlib-rs encoder behind `ImageBuffer::encode_png`. `Pixels::indexed` takes the palette and its alphas, and `PngEncoding::write` gives way to `PngEncoding::deflate` and `PngFile`.

#### Migration

```diff
- let pixels = Pixels::indexed(&indices, width).unwrap();
- encoder.set_palette(palette);
- PngEncoding::for_pixels(pixels).write(&mut writer, pixels, None)?;
+ let pixels = Pixels::indexed(&indices, width, &palette, alphas.as_deref()).unwrap();
+ let png = pixels.encode()?.into_ready();
```

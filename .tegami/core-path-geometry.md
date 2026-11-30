---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-svg: patch
---

# takumi-core returns its own path and geometry types instead of tiny-skia's

Code that passes takumi values to tiny-skia needs to convert them itself. `takumi-core` and `takumi-svg` no longer pull in tiny-skia or tiny-skia-path, and `takumi-raster` no longer pulls in tiny-skia. These APIs changed:

- `PathCommand::build_path` returns an `Option<takumi_core::path::Path>`, still `None` for a path with no segments.
- `SvgFilters::region` returns an `Option<takumi_core::geometry::Rect<f32>>`.
- The colour glyph gradients in `ColorPaint` carry their `transform` as an `Affine`.
- The conversions between takumi types and tiny-skia's `Transform`, `Pixmap`, `PixmapRef`, `BlendMode`, and `FilterQuality` are gone.
- `SvgStrokeStyle` converts into `takumi_core::path::Stroke` instead of tiny-skia's `Stroke`.

#### Migration

Build the tiny-skia values you still need yourself. A transform converts field by field, and a pixmap reads the buffer's premultiplied RGBA bytes.

```diff
- let transform = tiny_skia_path::Transform::from(affine);
+ let transform = tiny_skia_path::Transform::from_row(affine.a, affine.b, affine.c, affine.d, affine.x, affine.y);
- let pixmap = tiny_skia::PixmapRef::try_from(&buffer).ok();
+ let pixmap = tiny_skia::PixmapRef::from_bytes(buffer.data(), buffer.width(), buffer.height());
```

`SvgFilters::region` returns takumi's rect, whose edges are fields rather than methods.

```diff
- let left = filters.region().map(|region| region.left());
+ let left = filters.region().map(|region| region.left);
```

takumi no longer converts `BlendMode` and `ImageScalingAlgorithm` to tiny-skia's `BlendMode` and `FilterQuality`, so match the variants you use. `PlusLighter` maps to `Plus`, and `Pixelated` maps to `Nearest`.

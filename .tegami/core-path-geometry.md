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

`build_path` hands back takumi's path, which walks as `PathCommand` segments. Rebuild a tiny-skia path from them.

```diff
- let path = PathCommand::build_path(&commands)?;
+ let mut builder = tiny_skia_path::PathBuilder::new();
+ for segment in PathCommand::build_path(&commands)?.segments() {
+   match segment {
+     PathCommand::MoveTo(p) => builder.move_to(p.x, p.y),
+     PathCommand::LineTo(p) => builder.line_to(p.x, p.y),
+     PathCommand::QuadTo(c, p) => builder.quad_to(c.x, c.y, p.x, p.y),
+     PathCommand::CubicTo(c1, c2, p) => builder.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y),
+     PathCommand::Close => builder.close(),
+   }
+ }
+ let path = builder.finish()?;
```

A `ColorPaint` gradient's `transform` converts the same way as any other `Affine`, field by field.

```diff
- ColorPaint::Linear { transform, .. } => shader.transform(transform),
+ ColorPaint::Linear { transform, .. } => shader.transform(tiny_skia_path::Transform::from_row(transform.a, transform.b, transform.c, transform.d, transform.x, transform.y)),
```

An SVG stroke style now converts into takumi's `Stroke`. If you still stroke with tiny-skia, build its stroke from the style's fields.

```diff
+ use takumi_core::style::{LineCap, LineJoin};
+
- let stroke = tiny_skia::Stroke::from(&style);
+ let stroke = tiny_skia::Stroke {
+   width: style.width,
+   miter_limit: style.miter_limit,
+   line_cap: match style.cap {
+     LineCap::Butt => tiny_skia::LineCap::Butt,
+     LineCap::Round => tiny_skia::LineCap::Round,
+     LineCap::Square => tiny_skia::LineCap::Square,
+   },
+   line_join: match style.join {
+     LineJoin::Miter => tiny_skia::LineJoin::Miter,
+     LineJoin::Round => tiny_skia::LineJoin::Round,
+     LineJoin::Bevel => tiny_skia::LineJoin::Bevel,
+   },
+   dash: style.dash.as_ref().and_then(|(array, offset)| tiny_skia::StrokeDash::new(array.clone(), *offset)),
+ };
```

takumi no longer converts `BlendMode` and `ImageScalingAlgorithm` to tiny-skia's `BlendMode` and `FilterQuality`, so match the variants you use. `PlusLighter` maps to `Plus`, and `Pixelated` maps to `Nearest`.

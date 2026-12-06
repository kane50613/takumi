---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-svg: patch
  takumi-pdf: patch
---

# CSS gradients paint as Chrome does

`linear-gradient()`, `radial-gradient()`, `conic-gradient()` and their repeating forms now paint much closer to Chrome. You will see these changes:

- Oblique, radial and conic gradients no longer come out a step or two off from Chrome's colors, and a hard stop no longer jumps half a pixel.
- Gradients interpolated in `oklab`, `oklch`, `lab`, `lch`, `hsl`, `hwb` or another color space convert each pixel back to sRGB as Chrome does, with Skia's color-management math.
- A color hint such as `linear-gradient(black, 25%, white)` curves the transition as Chrome does, in sRGB unless the gradient names a color space with `in`, and a hint midway between its stops changes nothing. SVG and PDF output curve it the same way instead of passing through the sRGB midpoint at the hint.
- A length stop in an ellipse measures along its horizontal radius, so `radial-gradient(ellipse 10px 40px, red 5px, blue)` stays red until halfway out instead of an eighth of the way.
- A color stop before the start of the gradient line keeps its offset. A non-repeating radial gradient gives the stop at its center the color the gradient passes through there, as Chrome does, instead of the stop's own color.
- A percentage stop in a radial gradient of zero size keeps its fraction instead of resolving to 0.
- With the `dithering` option on, gradients dither with Chrome's 8x8 pattern. Dithering stays off by default.

Some pixels still differ from Chrome. Stop colors outside sRGB clip to sRGB first, and a `none` component in a stop color counts as 0 instead of taking the neighboring stop's value. Chrome first rounds each stop color through the gradient's color space, so a gradient in a space other than sRGB can still differ from it by a rounding step.

#### Migration

`takumi-core` no longer paints CSS gradients itself. `LinearGradientTile`, `RadialGradientTile` and the `GradientOverlayTile` trait they implemented have no replacement. To get a gradient's pixels, render it through takumi, for example as the `background-image` of a node. To draw a gradient with your own renderer, read its geometry and resolved stops instead.

```diff
- let tile = LinearGradientTile::new(&gradient, width, height, &sizing, current_color, false);
+ let (start, end) = gradient.end_points(width as f32, height as f32);
+ let geometry = gradient.resolve_geometry(width as f32, height as f32, &sizing, current_color);
+ let stops = geometry.stops();
```

```diff
- let tile = RadialGradientTile::new(&gradient, width, height, &sizing, current_color, false);
+ let geometry = gradient.resolve_geometry(width as f32, height as f32, &sizing, current_color);
+ let (center, radii) = ((geometry.cx, geometry.cy), (geometry.radius_x, geometry.radius_y));
```

`ResolvedGradientStop::resolve` takes the gradient's color interpolation method as its last argument. The stops it returns, like those from `stops()` on a resolved geometry, replace each color hint with the stops Chrome puts in its place, instead of one stop of the midpoint color. The new `ResolvedGradientItem::resolve` returns the stops and the hints, with offsets as fractions of the gradient line, and `ResolvedGradientItem::replace_hints` replaces those hints the same way while keeping the new colors unrounded.

```diff
- let stops = ResolvedGradientStop::resolve(&gradient.stops, length, &sizing, current_color);
+ let stops = ResolvedGradientStop::resolve(
+   &gradient.stops,
+   length,
+   &sizing,
+   current_color,
+   gradient.interpolation,
+ );
```

`LinearGradientFastPathKind` told whether a `LinearGradientTile` ran along an axis, and it has no replacement either. The gradient line from `LinearGradient::end_points` shows the same thing, as its start and end share an x or a y coordinate.

`ConicGradientTile::new` and `ColorLut::new` no longer take a `dither` flag. Drop the last argument.

```diff
- ConicGradientTile::new(&gradient, width, height, &sizing, current_color, false);
+ ConicGradientTile::new(&gradient, width, height, &sizing, current_color);
- ColorLut::new(&stops, axis_length, size, interpolation, false);
+ ColorLut::new(&stops, axis_length, size, interpolation);
```

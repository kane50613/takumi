---
packages:
  takumi: patch
  takumi-core: minor
  takumi-svg: patch
  takumi-pdf: patch
---

# Draw the same gradient in SVG and PDF as in an image

A PDF ignored the color space of a gradient such as `linear-gradient(in oklab, red, blue)`, and an SVG ignored it for a repeating gradient. Both now mix colors in that space.

In an ellipse such as `radial-gradient(50px 100px, red 25px, blue)`, a stop in pixels is now measured along the horizontal radius, as in an image and in Chrome.

An SVG now writes the stops of a gradient itself instead of 64 samples, and adds stops only where a color or transparency curves. The hard edges of a conic gradient sit where they belong.

`LinearGradient::resolve_geometry`, `RadialGradient::resolve_geometry` and `ResolvedGradientStop` are no longer in `takumi::prelude`. They described a gradient for the renderers and changed nothing in what you render. `LinearGradient::end_points` stays. `ConicGradient::resolve_center` and `ResolvedGradientItem::resolve` stay too, and take a `zoom` in place of the `SizingContext`.

`takumi_core::paint` has one `ResolvedGradient` for every output. `ConicGradientTile`, `ColorLut`, `SrgbStop`, `LinearGradientGeometry`, `RadialGradientGeometry` and `ResolvedGradientStop` are gone.

`image` is the `BackgroundImage` that holds the gradient, and `zoom` the number of device pixels per CSS px.

```diff
- let geometry = gradient.resolve_geometry(width, height, &sizing, current_color);
- let stops = SrgbStop::sampled(geometry.stops(), geometry.axis_length, gradient.interpolation);
+ let gradient = ResolvedGradient::new(&image, size, zoom, current_color);
+ let stops = gradient.map(|gradient| gradient.even_stops());
```

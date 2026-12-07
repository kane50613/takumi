---
packages:
  takumi-core: minor
  takumi: minor
---

# Colours keep their colour space until they are painted

A colour now keeps the space it was written in, its float values, and any `none` component. It becomes 8-bit sRGB when it is painted. `color-mix()` and relative colours now read their inputs unclipped:

- `color-mix()` and relative colours read an out-of-gamut colour such as `color(display-p3 0 1 0)` without clipping it first.
- A `none` component in `color-mix()` takes the other colour's value, and stays `none` when both colours lack it.
- `color(from …)` now parses, for example `color(from red display-p3 r g b)`.
- `color()` accepts `display-p3-linear`, and every space converts with Chrome's matrices and transfer functions.
- Animating between colours interpolates in Oklab unless both are legacy `rgb()`, `hsl()` or `hwb()` colours, as in Chrome.
- Computed colours serialize as Chrome does, for example `oklch(0.7 0.15 none)` and `color(display-p3 0 1 0)`.

Some colours still become 8-bit earlier:

- Gradient stops become 8-bit before the gradient interpolates them.
- The alpha of a legacy comma `rgba()` rounds to 8 bits when it is parsed, as in Chrome.
- A translucent colour outside sRGB can paint 1 off from Chrome, for example 127 where Chrome paints 128.

#### Migration

`ColorInput::Value` holds an `AbsoluteColor`, and `ColorInput::resolve`, `Animatable::interpolate` and `RenderContext::current_color` use `AbsoluteColor` in place of `Color`. Convert an 8-bit colour with `.into()`, and call `to_rgba8()` for the painted 8-bit colour.

```diff
- let fill = ColorInput::Value(Color([255, 0, 0, 255]));
- let painted: Color = fill.resolve(Color::black());
+ let fill = ColorInput::from(Color([255, 0, 0, 255]));
+ let painted: Color = fill.resolve(AbsoluteColor::BLACK).to_rgba8();
```

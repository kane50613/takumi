---
packages:
  takumi-core: minor
  takumi-pdf: patch
---

# Closed rects and dashed paths stroke closer to Chromium

Strokes of closed rects and dashed paths now follow Chromium in these cases:

- A closed rect strokes into an outer rect with mitered, bevelled, or rounded corners and an inner rect where the stroke leaves a hole, so its edges can shade a colour level differently.
- A dashed stroke with extremely many tiny dashes draws as a solid stroke instead of disappearing.
- A PDF form around a dashed stroke covers a square cap that reaches past a corner.

`takumi_core::path` gains `Path::rect_contour`, which returns the rect a path of lines traces as a `RectContour`, or `None` when the path is not one rect.

```rust
use takumi_core::path::PathBuilder;

let mut builder = PathBuilder::new();

builder.move_to(0.0, 0.0);
builder.line_to(10.0, 0.0);
builder.line_to(10.0, 5.0);
builder.line_to(0.0, 5.0);
builder.close();

if let Some(contour) = builder.finish().and_then(|path| path.rect_contour()) {
  assert!(contour.closed);
  assert_eq!(contour.rect.width(), 10.0);
}
```

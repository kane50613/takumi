---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-pdf: patch
  takumi-svg: patch
  takumi: patch
---

# Keep document resources separate from box styles

When boxes share a resolved style, they now share one reference to the document's fonts, images and clock. Each box keeps its own applied text decorations and HTML attributes.

#### Migration

In `takumi-core`, start the tree with `BoxStyle::builder()`. Functions that resolve lengths and colours can borrow its `ResolvedStyle`. Pass the document's `RenderResources` to image lookup.

`RenderOptions::take_render_context()` now returns `BoxStyle`. Its `style` field is a `ComputedStyle` instead of an `Rc<ComputedStyle>`. The accumulated `transform` now belongs to `NodePaint` in the scene.

```diff
- use takumi_core::context::RenderContext;
- let root = RenderContext::builder().fonts(fonts).sizing(sizing).build();
- let image = resolve_image(url, &root)?;
- let until = root.valid_until_ms();
- let style = root.style.as_ref();
- let transform = root.transform;
+ use takumi_core::context::BoxStyle;
+ let root = BoxStyle::builder().fonts(fonts).sizing(sizing).build();
+ let image = resolve_image(url, &root.resources)?;
+ let until = root.resources.valid_until_ms();
+ let style = &root.style;
+ let transform = paint.transform;
```

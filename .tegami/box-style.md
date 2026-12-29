---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi-pdf: patch
  takumi-svg: patch
  takumi: patch
---

# Keep document resources separate from box styles

When boxes share a resolved style, they now share one reference to the document's fonts, images and clock. Each box keeps its own applied text decorations and HTML attributes. The stable rendering APIs in `takumi` stay the same.

#### Migration

In `takumi-core`, start the tree with `BoxStyle::builder()`. Functions that resolve lengths and colours can borrow its `ResolvedStyle`. Pass the document's `RenderResources` to image lookup.

```diff
- use takumi_core::context::RenderContext;
- let root = RenderContext::builder().fonts(fonts).sizing(sizing).build();
- let image = resolve_image(url, &root)?;
- let until = root.valid_until_ms();
+ use takumi_core::context::BoxStyle;
+ let root = BoxStyle::builder().fonts(fonts).sizing(sizing).build();
+ let image = resolve_image(url, &root.resources)?;
+ let until = root.resources.valid_until_ms();
```

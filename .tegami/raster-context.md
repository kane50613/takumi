---
packages:
  takumi-core: minor
---

# Keep the same box ID when drawing under a transform

If you draw a scene with `takumi-core`, read each transform from `NodePaint`. The box keeps its ID when the renderer moves it into a layer.

#### Migration

```diff
- let context = RenderContext::builder().fonts(fonts).sizing(sizing).transform(space).build();
- let transform = context.transform;
+ let context = BoxStyle::root(RenderResources::builder().fonts(fonts).build(), sizing);
+ let transform = space * paint.transform;
```

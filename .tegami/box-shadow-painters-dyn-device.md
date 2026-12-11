---
packages:
  takumi-core: minor
---

# Box-shadow painting compiles once for every device, so the wasm is smaller

`BoxPainter::paint_normal_box_shadows` and `BoxPainter::paint_inset_box_shadows` take `&mut dyn PaintDevice`, like the border, outline, and decoration painters, instead of a generic device, which shrinks the optimized wasm by 1,159 bytes brotli. A caller passing `&mut D` compiles unchanged. Only code that names the device type, in a turbofish call or a function pointer such as `BoxPainter::paint_normal_box_shadows::<MyDevice>`, needs the change below.

#### Migration

Drop the device type from a call. A function pointer typed with `&mut MyDevice` takes `&mut dyn PaintDevice` instead.

```diff
-painter.paint_normal_box_shadows::<MyDevice>(origin, &mut device);
+painter.paint_normal_box_shadows(origin, &mut device);

-let paint: fn(&BoxPainter, Point<f32>, &mut MyDevice) = BoxPainter::paint_normal_box_shadows::<MyDevice>;
+let paint: fn(&BoxPainter, Point<f32>, &mut dyn PaintDevice) = BoxPainter::paint_normal_box_shadows;
```

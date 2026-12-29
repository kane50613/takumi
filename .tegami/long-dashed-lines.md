---
packages:
  takumi-core: minor
  takumi-raster: patch
  takumi: patch
---

# Very long dashed lines render faster

A dashed line that runs far outside the picture now draws only the dashes near it. Takumi used to outline every dash first, up to a million of them.

#### Migration

In `takumi-core`, `Path::stroke` takes a third argument, the part of the path's space that is visible. Pass `None` to outline every dash.

```diff
- path.stroke(&stroke, resolution_scale)
+ path.stroke(&stroke, resolution_scale, None)
```

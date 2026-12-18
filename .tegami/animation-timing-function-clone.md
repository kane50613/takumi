---
packages:
  takumi-core: major
  takumi: major
---

# `AnimationTimingFunction` is no longer `Copy`

A `linear()` easing curve now owns its points, so `AnimationTimingFunction` and `LinearEasing` are `Clone` but not `Copy`. A curve is freed with its last owner, and a process no longer stops accepting new `linear()` curves after a fixed number of points.

#### Migration

```diff
- let function = animation.timing_function;
+ let function = animation.timing_function.clone();
```

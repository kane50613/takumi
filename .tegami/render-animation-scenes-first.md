---
packages:
  takumi-js: major
---

# `renderAnimation` takes its scenes first

`renderAnimation(scenes, options)` takes the scenes as its first argument, as `render(input, options)` and `measure(input, options)` take their content. `RenderAnimationOptions` no longer has `scenes`. The renderer from `createRenderer()` changes the same way.

#### Migration

```diff
- await renderAnimation({
-   width: 600,
-   height: 400,
-   fps: 30,
-   format: "webp",
-   scenes: [{ node: <Intro />, durationMs: 1000 }],
- });
+ await renderAnimation([{ node: <Intro />, durationMs: 1000 }], {
+   width: 600,
+   height: 400,
+   fps: 30,
+   format: "webp",
+ });
```

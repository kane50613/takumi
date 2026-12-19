---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
---

# Times are milliseconds and carry no unit in their names

A scene's `durationMs` is now `duration`, and the render option `timeMs` is now `time`. Both still count milliseconds. The old keys are no longer read.

#### Migration

```diff
- await renderAnimation([{ node: <Intro />, durationMs: 1000 }], options);
+ await renderAnimation([{ node: <Intro />, duration: 1000 }], options);
```

```diff
- await render(<Intro />, { width: 1200, height: 630, timeMs: 500 });
+ await render(<Intro />, { width: 1200, height: 630, time: 500 });
```

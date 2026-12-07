---
packages:
  takumi-core: minor
---

# Keep the unit a time literal is written in

A specified `<time>` now serializes in the unit the author wrote, with Blink's six significant digits, as Chrome does. `AnimationTime` gains a `Seconds` variant for a time written in `s`, and the Tailwind `animate-*` presets use it:

```diff
- animation-duration: 1000ms
+ animation-duration: 1s
```

Match on `AnimationTime::Seconds` wherever you match on `AnimationTime::Milliseconds`, or read the time through `AnimationTime::milliseconds`.

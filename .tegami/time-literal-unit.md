---
packages:
  takumi-core: minor
---

# Keep the unit a time literal is written in

A specified `<time>` now serializes in the unit the author wrote, as Chrome does.

- A time written in `s` stays in `s`.
- A time keeps Blink's six significant digits.
- `AnimationTime` gains a `Seconds` variant for a time written in `s`.
- The Tailwind `animate-*` presets use `Seconds`, so their durations serialize in `s`, such as `1s` for `animate-spin`.

```diff
  /* animation-duration: 1.5s */
- 1500ms
+ 1.5s
  /* animation-duration: 1.234567ms */
- 1.234567ms
+ 1.23457ms
```

#### Migration

A `match` on `AnimationTime` needs an arm for `AnimationTime::Seconds`. The renderer saturates a time past the float range, so the arm does too:

```diff
  let milliseconds = match &time {
    AnimationTime::Milliseconds(milliseconds) => Some(*milliseconds),
+   AnimationTime::Seconds(seconds) => {
+     Some((f64::from(*seconds) * 1000.0).clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32)
+   }
    AnimationTime::Math(_) => None,
  };
```

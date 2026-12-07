---
packages:
  takumi-core: minor
---

# Math functions take times, frequencies and resolutions

`calc()` and the other math functions now work wherever a time or resolution goes, simplified and serialized as in Chrome:

- `animation-duration`, `animation-delay`, and the times of the `animation` shorthand, which read the element's font
- the `resolution` media feature and its `min-` and `max-` forms
- a registered `<time>` or `<resolution>` custom property

Dividing a time, frequency or resolution by another of its kind gives a number.

```css
/* Before: invalid. After: serializes as calc(1.5s) and runs for 1.5s */
animation-duration: calc(1s + 500ms);
/* 20s at a 20px font size */
animation-delay: calc(1s * 1em / 1px);
@media (min-resolution: calc(96dpi * 2)) {
}
/* Before: invalid. After: 1000 */
z-index: calc(1s / 1ms);
```

`animation-duration` no longer takes a negative time, as in Chrome, and a math function in it computes to 0 or more:

```css
/* Before: duration -1s. After: invalid */
animation-duration: -1s;
/* Before: duration -1s, delay 0s. After: duration 0s, delay -1s */
animation: -1s fade;
```

A media query's `em`, `ex`, `ch` and `lh` now resolve in CSS px at any device pixel ratio. With the default 16px viewport font, `(max-width: 40em)` means 640 CSS px, as in Chrome.

#### Migration

`AnimationTime` is an enum, with `AnimationTime::Milliseconds` for a literal and `AnimationTime::Math` for a math function. It is no longer `Copy`.

```diff
- let time = AnimationTime { milliseconds: 1000.0 };
+ let time = AnimationTime::from_milliseconds(1000.0);
- let milliseconds = time.milliseconds;
+ let milliseconds = match &time {
+   AnimationTime::Milliseconds(milliseconds) => Some(*milliseconds),
+   // A math function computes against the element it applies to.
+   AnimationTime::Math(_) => None,
+ };
- let copy = time;
+ let copy = time.clone();
```

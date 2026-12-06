---
packages:
  takumi-core: minor
---

# Math functions take times, frequencies and resolutions

`animation-duration`, `animation-delay`, the `animation` shorthand, a `resolution` media query, and a registered `<time>` or `<resolution>` custom property now take `calc()` and the other math functions, computed and serialized as in Chrome. A time or resolution can read the element's font, and dividing one by another of its kind gives a number.

```css
/* Before: invalid. After: specified as calc(1.5s), computed as 1.5s */
animation-duration: calc(1s + 500ms);
/* 20s at a 20px font size */
animation-delay: calc(1s * 1em / 1px);
@media (min-resolution: calc(96dpi * 2)) {
}
z-index: calc(1s / 1ms); /* 1000 */
```

`animation-duration: -1s` is now invalid, as in Chrome, and `animation: -1s fade` takes the negative time as its delay instead of its duration. A math function in `animation-duration` computes to 0 or more.

A media query's `em`, `ex`, `ch` and `lh` now resolve in CSS px at any device pixel ratio, so `(max-width: 40em)` means 640 CSS px as in Chrome.

#### Migration

`AnimationTime` is an enum, with `AnimationTime::Milliseconds` for a literal and `AnimationTime::Math` for a math function. It is no longer `Copy`.

```diff
- let milliseconds = time.milliseconds;
+ let AnimationTime::Milliseconds(milliseconds) = time else { /* a math function */ };
- let copy = time;
+ let copy = time.clone();
```

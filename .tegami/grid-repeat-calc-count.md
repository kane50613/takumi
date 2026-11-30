---
packages:
  takumi-core: minor
---

# A `repeat()` count in a grid template can be a `calc()`

`repeat()` in `grid-template-columns` and `grid-template-rows` now takes a math function for its count, as Chrome does. The template used to be dropped.

```css
grid-template-columns: repeat(calc(6 / 2), 10px);
/* Before: the declaration was ignored, so the grid had one column */
/* After: three 10px columns */
```

The count now follows Chrome's rules:

- A written count must be a whole number of at least 1. `repeat(2.5, 10px)` is invalid, where it used to repeat twice.
- A math function rounds to a whole number, and one below 1, such as `calc(0.2)`, repeats once.
- A count above 65535 repeats in full, up to 10,000,000 tracks in all. It used to wrap around, so `repeat(70000, 1px)` made 4464 columns.

#### Migration

`GridRepetitionCount::Count` holds a `u32` instead of a `u16`.

```diff
- GridRepetitionCount::Count(3u16)
+ GridRepetitionCount::Count(3u32)
```

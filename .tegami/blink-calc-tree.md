---
packages:
  takumi-core: minor
---

# `calc()` keeps every unit and serializes as Chrome does

A math function now parses into Blink's expression tree, so a `calc()` keeps any number of units instead of failing past four, and simplifies and serializes as Chrome writes it. Its terms sort numbers first, then percentages, then each unit by name, with numbers distributed into a sum. A computed value keeps px and a percentage, or the tree of functions that needs the percentage basis.

`Length::Calc` is replaced by `Length::Calculated`, which holds a computed `CalculationValue`. A specified math function is always `Length::Math`.

```css
/* Before: invalid. After: calc(1em + 1px + 1rem + 1vh + 1vw) */
width: calc(1px + 1em + 1rem + 1vh + 1vw);
/* Serializes as calc(-5% - 1em + 10px), and computes to calc(-5% - 10px) at a 20px font size */
width: calc(10px - (1em + 5%));
```

`Length` is no longer `Copy`, because a math function holds its expression tree instead of an index into a table that never shrank. The style types that hold a length, such as `Size`, `MaxSize`, `LineWidth`, `BorderRadius` and `PositionComponent`, are no longer `Copy` either.

#### Migration

```diff
- let copy = length;
+ let copy = length.clone();
```

---
packages:
  takumi-core: minor
---

# `calc()` keeps every unit and serializes as Chrome does

A `calc()` or other math function can now mix any number of units. Before, one with more than four units was invalid. Math functions also simplify and serialize as Chrome writes them:

- Terms sort numbers first, then percentages, then each unit by name.
- A number multiplies into a sum, so `calc(2 * (10px - 1em))` becomes `calc(-2em + 20px)`.
- A computed value keeps px and a percentage, or the whole function when it needs the percentage basis.

`Length::Calc` is replaced by `Length::Calculated`, which holds a computed `CalculationValue`. A specified math function is always `Length::Math`.

```css
/* Before: invalid. After: calc(1em + 1px + 1rem + 1vh + 1vw) */
width: calc(1px + 1em + 1rem + 1vh + 1vw);
/* Serializes as calc(-5% - 1em + 10px), and computes to calc(-5% - 10px) at a 20px font size */
width: calc(10px - (1em + 5%));
```

`Length` is no longer `Copy`, because a math function holds its expression tree instead of an index into a table that never shrank. The style types that hold a length, such as `Size`, `MaxSize`, `LineWidth`, `BorderRadius` and `PositionComponent`, are no longer `Copy` either.

#### Migration

A specified math function is `Length::Math`. Computing it gives `Length::Px` or `Length::Percentage` when it reduces to px or to a percentage alone, as `calc(25% * 2)` computes to `Length::Percentage(50.0)`, and `Length::Calculated` when it keeps both or needs the percentage basis. Match `Length::Math` and `Length::Calculated` where you matched `Length::Calc`, and clone a length where you copied it.

```diff
- Length::Calc(_) => length.to_css_string(),
+ Length::Math(_) | Length::Calculated(_) => length.to_css_string(),
- let copy = length;
+ let copy = length.clone();
```

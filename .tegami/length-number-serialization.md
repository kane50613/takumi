---
packages:
  takumi-core: patch
---

# Lengths write their numbers as Chrome does

A length now serializes its number as Blink's `CSSNumericLiteralValue` does: six significant digits, and an exponent past six integer digits. A registered `<length>` or `<length-percentage>` custom property computes to the same form.

```css
/* Before: 1.2345679px. After: 1.23457px */
margin-left: 1.23456789px;
/* Before: 10000000px. After: 1e+07px */
margin-left: 10000000px;
```

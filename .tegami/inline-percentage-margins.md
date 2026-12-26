---
packages:
  takumi-core: patch
---

# Percentage margins work on floats and inline elements

A percentage `margin` on a float, an `inline-block`, or an image in a line was ignored. So was a percentage `margin` or `padding` on a `<span>`. Two columns of `float: left; width: 40%; margin-right: 10%` now have their gap.

- In right-to-left text, the left and right margins of an `inline-block` no longer swap.
- `text-indent: calc(1px - 100%)` is no longer ignored.
- With `unicode-bidi: plaintext`, a tab in a right-to-left paragraph no longer reverses the words around it.

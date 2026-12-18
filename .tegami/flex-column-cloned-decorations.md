---
packages:
  takumi-core: patch
---

# A column flex item no longer covers a cloned item that broke across pages

In a column flex container, the item after a `box-decoration-break: clone` item that breaks across pages now starts below that item's last fragment. Before, it started higher by the border and padding the item repeats at each break, and painted over the item's last lines.

```diff
  <div style="display: flex; flex-direction: column">
    <div style="padding: 20px; box-decoration-break: clone">…breaks across a page…</div>
    <div>Next card</div>
  </div>
- "Next card" starts 40px too high on the second page, over the first card's last lines
+ "Next card" starts below the first card's bottom padding
```

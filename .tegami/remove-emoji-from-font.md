---
packages:
  takumi-js: major
---

# `emoji: "from-font"` is removed

`emoji: false` leaves every emoji to the fonts, as `"from-font"` did.

#### Migration

```diff
- await render(<Card />, { emoji: "from-font" });
+ await render(<Card />, { emoji: false });
```

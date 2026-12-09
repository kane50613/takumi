---
packages:
  takumi-core: minor
---

# The `cap` and `rcap` length units

`cap` resolves to the cap height of the element's first available font, and `rcap` to the root element's, as in Chrome. A font without an `OS/2` cap height takes its ascent. A common use trims half the leading from a line of capitals.

```html
<div style="font-size: 100px; line-height: 1; padding-top: calc((1lh - 1cap) / 2)">Title</div>
```

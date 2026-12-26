---
packages:
  takumi-core: patch
---

# Round inner corners from the used `border-radius`

A `border-radius` too large for its box is scaled down to fit. takumi shrank the padding and content box corners from the radius as written, so when the corners differ, `background-clip`, border edges and content clipping could round them far more than the outer edge.

```css
/* On an 80px box the content box's top-left corner was 8px round, and is now 1px, as in browsers. */
.leaf {
  padding: 20px;
  border-radius: 50px 110px 80px 40px;
  background-clip: content-box;
}
```

---
packages:
  takumi-core: patch
---

# Inline outlines wrap the inline-blocks inside them

An `outline` on an inline element now goes around the inline-blocks, images, and floats inside it, as in Chrome. It used to trace only the element's line boxes, so a box taller than the line poked out of the outline, and the outline drew no bump around it.

```html
<span style="outline: 2px solid red"
  >text <span style="display: inline-block; height: 50px">box</span> text</span
>
```

The box's border box joins the outline after `position: relative` and `transform` move it. An element whose pieces on different lines don't touch now draws them as one outline, so a dashed or dotted outline with rounded corners spaces its dashes along all the pieces at once, as Chrome does.

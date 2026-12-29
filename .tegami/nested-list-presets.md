---
packages:
  takumi-core: patch
---

# Nested HTML lists keep the surrounding line spacing

Lists inside another list no longer add a blank line above and below. Nested bullets change from discs to circles and then squares. Your CSS still controls margins and markers.

```html
<ol>
  <li>
    First
    <ul>
      <li>Detail</li>
    </ul>
  </li>
</ol>
<!-- Before: a disc and an extra 1em margin above the inner list. -->
<!-- After: a circle and no extra margin. -->
```

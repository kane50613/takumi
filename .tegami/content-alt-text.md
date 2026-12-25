---
packages:
  takumi-core: minor
---

# Draw generated content that has alternative text

`content` now accepts alternative text after a `/`. Before, the whole declaration was dropped, so an icon written this way was missing.

```css
.icon::before {
  content: "\f015" / "";
}
```

The alternative text itself is not written to SVG or PDF yet.

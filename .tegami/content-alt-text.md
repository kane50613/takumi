---
packages:
  takumi-core: minor
  takumi-pdf: minor
---

# Draw generated content that has alternative text

`content` now accepts alternative text after a `/`. Before, the whole declaration was dropped, so an icon written this way was missing.

```css
.icon::before {
  content: "\f015" / "";
}
```

In a tagged PDF, the content is read as its alternative text, and an empty alternative makes it decorative. An image in `content` takes it as its alt text. SVG output does not carry it.

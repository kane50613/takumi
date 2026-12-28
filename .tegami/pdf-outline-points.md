---
packages:
  takumi-pdf: patch
---

# PDFs report a glyph with too many points

A CFF2 or variable font whose glyph has more points or contours than an embedded font can store now fails with an error.

```ts
// `font` has a glyph with 70,000 points.
await render(html, { fonts: [font] });

// Before
// A PDF whose font counts 4,464 points.

// After
// The render rejects.
```

---
packages:
  takumi-js: patch
  takumi-pdf: patch
---

# Clearer errors and option hints for common mistakes

Calling `render()` with `format: "svg"` now points to `renderSvg()`, calling `renderAnimation()` with two arguments points to the single-object form, and unknown option warnings now hint at `timeMs`, `emoji`, `outline`, `size`, `pdfa`, `authors`, `description`, and `lang`.

```ts
await render(card, { width: 1200, height: 630, format: "svg" });

// Before
// Error: InvalidArg, unknown variant `svg`, expected one of `webp`, `png`, `jpeg`, `ico`, `raw`

// After
// TypeError: render() does not output SVG. Call `renderSvg(element, options)` instead.
```

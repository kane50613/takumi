---
packages:
  takumi-core: minor
---

# `outline-style: auto` draws Chrome's focus ring

`outline-style: auto` and `outline: auto` now draw the two-tone focus ring Chrome draws, where they used to be ignored. The ring is 3px wide, whatever `outline-width` says: a 2px white outer ring around a 1px ring in `outline-color`. In a dark color scheme, the outer ring is near black.

```html
<button style="outline: auto; outline-offset: 2px">Save</button>
```

- The ring follows `border-radius` and `corner-shape`, with corners at least 3px round.
- Around an inline element that wraps, one ring encloses all its lines.
- `outline-offset` moves the ring, and a border tucks it in by up to a pixel.
- `outline: auto 0` still draws the ring.

`outline-width: auto` and `border-width: auto` are now rejected as invalid, as in a browser.

#### Migration

`outline-style` now holds an `OutlineStyle` instead of a `BorderStyle`, and `BoxPainter::outline` returns a `BoxOutline`.

```diff
- StyleDeclaration::outline_style(BorderStyle::Solid)
+ StyleDeclaration::outline_style(OutlineStyle::Solid)
```

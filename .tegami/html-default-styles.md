---
packages:
  takumi-core: minor
  takumi: minor
  "@takumi-rs/helpers": minor
  "@takumi-rs/core": minor
  "@takumi-rs/wasm": minor
  takumi-pdf: minor
  takumi-paint: minor
  takumi-cli: minor
---

# `<hr>`, `hidden`, `<dialog>`, and list `type` draw as in Chrome

HTML and JSX now follow Chrome in these places:

- `<hr>` draws a line. It took up space but drew nothing.
- An element with `hidden` and a `<dialog>` without `open` draw nothing. An open `<dialog>` is a framed box over the content.
- `type` on `<ol>`, `<ul>`, and `<li>` picks the marker, such as `<ol type="a">`.
- `<var>` is italic. In HTML, `<strike>`, `<tt>`, and `<nobr>` have their styles too.
- An `inset`, `outset`, `groove`, or `ridge` border without a colour is shaded from light gray, not from the text colour. Tables keep the text colour.

An `<hr>` you styled with only `height` and `background` gains a 1px border on each side, as it has in Chrome. Add `border: 0` to remove it.

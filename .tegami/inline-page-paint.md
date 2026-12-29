---
packages:
  takumi-pdf: patch
  takumi-paint: patch
  takumi-core: minor
  takumi: patch
---

# Keep text and links on the right PDF page

A page break in a table could repeat text and its link on the next page. A floated `<input>` inside a block nested in an inline element could also lose its value at a page break. Both now appear once on the page where they belong.

An ellipsis now uses the line’s text style, even when the first inline box is hidden. In `takumi-paint`, a hyphen added at a line break has no `cluster` because it has no character in the run’s source text.

#### Migration

In `takumi-core`, replace the deprecated SVG aliases with the types shared by SVG and CSS.

```diff
- use takumi_core::resources::image::{SvgLineCap, SvgLineJoin, SvgSpreadMethod};
+ use takumi_core::style::{LineCap, LineJoin};
+ use takumi_core::paint::SpreadMethod;
```

---
packages:
  takumi-core: patch
---

# SVG stroke caps, joins, and spread methods share the CSS enums

`SvgStrokeStyle` and `SvgGradient` now hold `takumi_core::style::LineCap`, `LineJoin`, and `takumi_core::paint::SpreadMethod`. The variants keep their names, and `SvgLineCap`, `SvgLineJoin`, and `SvgSpreadMethod` stay as deprecated aliases of them, so existing code still compiles.

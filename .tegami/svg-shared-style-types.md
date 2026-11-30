---
packages:
  takumi-core: patch
---

# SVG stroke caps, joins, and spread methods share the CSS enums

`SvgStrokeStyle` and `SvgGradient` now hold `takumi_core::style::LineCap`, `LineJoin`, and `takumi_core::paint::SpreadMethod`. The variants keep their names, and `SvgLineCap`, `SvgLineJoin`, and `SvgSpreadMethod` stay as deprecated aliases of them, so existing code still compiles.

#### Migration

Import the shared enums and rename their uses before the deprecated aliases go away. The variants keep their names.

```diff
- use takumi_core::resources::image::{SvgLineCap, SvgLineJoin, SvgSpreadMethod};
+ use takumi_core::{paint::SpreadMethod, style::{LineCap, LineJoin}};
- let cap = SvgLineCap::Round;
+ let cap = LineCap::Round;
```

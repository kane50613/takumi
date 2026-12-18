---
packages:
  takumi-core: major
  takumi: major
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
---

# Vendor prefixes follow Chromium

A `-webkit-` property now applies only when Chromium reads it, and as the property Chromium maps it to. `-webkit-border-end-color` sets `border-inline-end-color`, where it used to drop, and `-webkit-box-shadow` still sets `box-shadow`. `-moz-`, `-ms-`, and `-o-` properties, and `-webkit-` names Chromium does not know, now drop without a warning instead of applying, as they do in Chrome.

#### Migration

```diff
- .card { -moz-box-shadow: 0 0 12px black; }
+ .card { box-shadow: 0 0 12px black; }
```

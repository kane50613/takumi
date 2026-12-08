---
packages:
  takumi-core: minor
  takumi-raster: patch
---

# CSS color filters on translucent pixels round as SVG filters do

`grayscale()`, `sepia()`, `saturate()`, `hue-rotate()`, `brightness()`, `contrast()`, `invert()`, and `opacity()` now run through the same color filters as `feColorMatrix` and `feComponentTransfer`. Translucent pixels, such as a blurred edge, no longer lose a level to 8-bit unpremultiplying, and these filters render faster on translucent content.

#### Migration

`Filter::categorize`, `Filter::transfer_table`, `FilterCategory`, `TransferChannel`, and `paint::compose_transfer_table` are gone. `Filter::transfer_tables` returns the red, green, blue, and alpha tables of `brightness()`, `contrast()`, `invert()`, and `opacity()`.

```diff
-if let Some(TransferChannel::Rgb(table)) = filter.transfer_table() {
+if let Some([Some(table), _, _, _]) = filter.transfer_tables() {
```

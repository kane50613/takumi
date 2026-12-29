---
packages:
  takumi-core: minor
  takumi-pdf: patch
  takumi-raster: patch
---

# Hand a page's layers directly to its painter

A streamed page can use the same layers to measure its extent, read headings and draw its contents. The stream now hands those layers to the painter through a mutable borrow.

#### Migration

In `takumi-core`, read the page size before taking its window. Finish using that window before requesting another.

```diff
- let scene = stream.window(index)?;
  let size = stream.sizes().size(index);
+ let scene = stream.window(index)?;
```

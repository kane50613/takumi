---
packages:
  takumi-pdf: minor
  takumi-core: minor
---

# Add bleed to printed pages

Set `@page { bleed: 3mm }` to print 3 mm beyond each edge. The PDF records the finished size in TrimBox and the extent of the bleed in BleedBox. Page backgrounds paint to the bleed edge.

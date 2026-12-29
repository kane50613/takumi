---
packages:
  takumi-core: patch
  takumi: patch
---

Paginated tables resume directly from their rows and cells. Layout shares empty child lists and allocates grid data only for boxes that need it. Exported paint trees keep each element’s original child indices when flex items paint in a different order.

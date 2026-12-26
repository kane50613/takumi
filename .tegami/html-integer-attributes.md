---
packages:
  takumi-core: patch
---

# Integer attributes are read as a browser reads them

`<ol start="3.">`, `<li value="2px">`, and `<select size="3px">` now count as 3, 2, and 3. They were ignored.

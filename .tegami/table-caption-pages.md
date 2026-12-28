---
packages:
  takumi-core: patch
---

# Tables inside captions can span PDF pages

A PDF could fail to render when a table inside a `<caption>` continued onto another page. The nested table now breaks across pages the same way it does on its own.

---
packages:
  takumi-core: patch
---

# Drop negative `flex-grow` and `flex-shrink`

A negative flex factor is invalid CSS. takumi now drops the declaration with a warning, as browsers do, in `flex-grow`, `flex-shrink`, the `flex` shorthand and the `grow-*` and `shrink-*` utilities. Before, it laid the item out with the negative value.

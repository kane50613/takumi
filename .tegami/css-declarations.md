---
packages:
  takumi-core: patch
---

# CSS declarations share the same cascade rules

Styles with `var()` and `revert-layer` keep their existing fallback behavior, including when the variable expands to a shorthand.

---
packages:
  takumi-core: patch
---

# An address in a `var()` fallback keeps its `/*`

`var(--image, url(https://example.com/a.png/*b))` lost everything from `/*` on, because an unquoted address was read as if a comment began in it. The fallback is now read with the CSS tokenizer.

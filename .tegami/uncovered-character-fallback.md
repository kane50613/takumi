---
packages:
  takumi-core: patch
---

# A character no font has no longer hides the ones after it

When no font has a character, the characters after it still draw from the fallback font that has them. Before, fallback stopped at the first character no font has, so the rest of the run drew as empty boxes, and a PDF render failed naming characters its fonts cover.

```diff
  <p style="font-family: Geist">⃁※</p>
- ※ draws as an empty box, though Noto Sans TC is registered
+ ※ draws from Noto Sans TC
```

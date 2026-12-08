---
packages:
  takumi-core: patch
---

# Pick a font for every Unicode 18 standardized variation sequence

When a font has the base character but not the variant a standardized variation sequence asks for, takumi now looks for a fallback font for all of Unicode 18's sequences. That includes the supplementary-plane ones, such as the chancery and roundhand forms of mathematical script letters, which it skipped before.

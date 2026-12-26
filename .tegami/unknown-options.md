---
packages:
  takumi-pdf: patch
  takumi-paint: patch
---

# An option with a wrong name is reported

`takumi-pdf` and `takumi-paint` now print a warning for an option they do not have, and name the closest one. Before, a typo such as `heder` was left out without a word.

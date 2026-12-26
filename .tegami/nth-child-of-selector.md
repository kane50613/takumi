---
packages:
  takumi-core: patch
---

# `:nth-child(… of S)` and `:nth-last-child(… of S)` rules now apply

A rule whose selector used `of` inside one of these pseudo-classes was dropped without a warning.

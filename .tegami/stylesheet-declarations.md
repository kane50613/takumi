---
packages:
  takumi-core: patch
---

# Style attributes and keyframes share declaration parsing

Style attributes still accept `!important`. Keyframes still ignore declarations marked `!important`. Both now look up each property name once.

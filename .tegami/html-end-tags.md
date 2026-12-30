---
packages:
  takumi-core: patch
---

# HTML end tags parse faster

The parser now keeps count of the open element names, so it reads end tags faster.

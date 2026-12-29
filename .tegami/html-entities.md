---
packages:
  takumi-core: patch
---

# HTML character references take less space

The HTML parser stores each name once. It still recognizes all 2,231 spellings, including names such as `&amp` that can omit the semicolon.

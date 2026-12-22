---
packages:
  takumi-pdf: patch
---

# A PDF names the weight of a variable font it embeds

The PDF now names the instance of a variable font that each text uses, and gives its stem width and slant. Before, every weight had the name of the font's default instance, so programs that read the weight from the name took all text for the same one.

```diff
  Noto Sans TC at 400 and 700
- NotoSansTC-Thin, NotoSansTC-Thin
+ NotoSansTC-Regular, NotoSansTC-Bold
```

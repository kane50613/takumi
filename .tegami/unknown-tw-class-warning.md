---
packages:
  takumi-core: patch
---

# Warn about a `tw` class Takumi does not know

`tw="bg-bleu-600"` vanished without a word. Takumi now warns about it, once per render.

```diff
  <span tw="bg-bleu-600 text-white">New</span>
+ takumi: ignored the class `bg-bleu-600` in `tw="bg-bleu-600 text-white"` of a <span>, since takumi does not know it. Check its spelling.
```

It also covers a theme value nothing defines, such as `font-brnd`, and an unknown breakpoint, such as `tablte:flex`.

It stays quiet for `class`, for marker classes such as `group` and `peer`, for a class your style sheet names in a selector or an `@utility`, and for classes that only matter to a live page, such as `hover:underline`, `cursor-pointer`, and `transition`.

`--deny-warnings` now fails on a document with such a class.

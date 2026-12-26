---
packages:
  takumi-core: patch
---

# Warn about an image nothing provides

`<img src="covers/friday.png">` with no matching entry in `images` was left blank without a word. So were `background-image: url(/logo.png)` and `<img src="">`. Takumi now warns about each, once per render.

```diff
  <img src="covers/friday.png">
+ takumi: left out the image "covers/friday.png" of an <img>, since nothing provides it and it is not a full URL. Pass its bytes in `images`, or use a full URL.
```

The command line tool keeps its own warning for a file it cannot read, and says nothing more.

`--deny-warnings` now fails on `<img src="">`.

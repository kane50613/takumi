---
packages:
  takumi-core: patch
---

# `offset-path` and SVG `textPath` place content where Chrome does

Elements on an `offset-path` and glyphs on an SVG `textPath` now sit at the points and angles Chrome computes. On a curve they were up to a quarter pixel off.

- An `offset-path: inset()` with `round` corners follows its rounded corners instead of the square box.
- An `offset-path: path()` wraps `offset-distance` around the path only when its last subpath is closed, as Chrome does.
- An `offset-path` of no length places the element at the path's start instead of leaving it where layout put it.

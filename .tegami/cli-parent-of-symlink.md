---
packages:
  takumi-cli: patch
  "@takumi-rs/cli": patch
---

# `..` after a symlink names the directory other programs name

In a path such as `link/..`, `takumi` now follows the symlink before it steps up, as Unix does. Windows still steps up by name.

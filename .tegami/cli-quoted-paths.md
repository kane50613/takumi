---
packages:
  takumi-cli: patch
---

# The `--allow-read` hint can be pasted as it is

When a document reads a file outside its directory, the CLI suggests an `--allow-read` or `--root` flag. A directory with a space or another special character in its name is now quoted for your shell.

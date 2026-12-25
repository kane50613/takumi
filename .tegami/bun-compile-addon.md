---
packages:
  "@takumi-rs/core": minor
---

# bun build includes the native addon

`bun build --compile` now puts the native addon inside the executable, and `bun build --target=bun` copies it next to the bundle. Before, the output only ran where `node_modules` was present, unless you imported the addon as a file and set `TAKUMI_CORE_TARGET`. You can remove that workaround.

To compile for another platform, install that platform's addon first, such as with `bun install --os=linux --cpu=x64`.

---
packages:
  takumi-js: patch
---

# The first render starts sooner after `require()`

`require("takumi-js")` now loads the native renderer through Node's own module loader, so the first card in a new process is ready about 6 ms sooner. `import` works as before.

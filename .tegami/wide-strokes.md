---
packages:
  takumi-core: patch
---

# Very thick or very enlarged curves render at once

A curved line millions of pixels thick or enlarged millions of times, such as a wavy underline or the border of a rounded box, could take minutes to render. It now renders at once. Curves at ordinary sizes are drawn as before.

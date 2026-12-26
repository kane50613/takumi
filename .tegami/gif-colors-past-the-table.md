---
packages:
  takumi-core: patch
---

# Read animated GIFs with colors past their color table

Some GIF writers mark transparent pixels with a color number their color table does not have. Every frame after the first of such a GIF came out broken. takumi now reads them as browsers do, and decodes GIFs faster.

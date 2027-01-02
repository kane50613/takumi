---
packages:
  takumi-cli: patch
  "@takumi-rs/cli": patch
---

# Pages with more than 1,024 files render with a warning

The CLI tries up to 1,024 files for a page, skips the rest, and names each in a warning. Before, the whole render failed. A file above 32 MiB, or 256 MiB in total, still ends the render.

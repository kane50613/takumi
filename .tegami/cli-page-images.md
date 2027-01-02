---
packages:
  takumi-cli: minor
  "@takumi-rs/cli": minor
  takumi-pdf: minor
  takumi-raster: minor
  takumi-svg: minor
  takumi: minor
---

# Render paged documents as one image per page

- Render paginated documents as one PNG, JPEG, WebP, or SVG per page with a `%d` (or zero-padded `%03d`) placeholder in `-o`, matching the PDF layout (`@page` rules, margin boxes, `--page`, `--margin`, `--pages`, `--header`, `--footer`, `--background`, `--dpr`, and `--quality`).

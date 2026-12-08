---
packages:
  takumi-raster: patch
---

# `mix-blend-mode` and `background-blend-mode` round as Chromium does

Elements and images blended with `multiply`, `screen`, `overlay`, `darken`, `lighten`, `hard-light`, `difference`, or `exclusion` now round each channel as Chromium's 8-bit pipeline does, where many pixels used to come out a level off.

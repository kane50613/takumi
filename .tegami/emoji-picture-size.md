---
packages:
  takumi-core: patch
  takumi-raster: patch
  takumi-svg: patch
  takumi-pdf: patch
---

# Emoji fonts take less memory

Fonts that store their emoji as pictures, such as Noto Color Emoji, keep each emoji at the size it is drawn instead of its full size. An emoji whose picture is damaged still draws its outline, in a PDF now in the color of the text.

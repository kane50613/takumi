---
packages:
  takumi-core: patch
  takumi-pdf: patch
---

# Phone photos are no longer drawn sideways

Takumi now applies the EXIF orientation of a JPEG, PNG or WebP image, as browsers do with the initial `image-orientation: from-image`. Before, it drew the pixels in the order the file stored them.

The natural size of a rotated image changes with it. A photo stored as 4032×3024 with a quarter-turn orientation now measures 3024×4032, so a box sized from the image lays out differently.

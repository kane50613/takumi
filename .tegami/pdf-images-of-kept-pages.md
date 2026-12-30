---
packages:
  takumi-pdf: patch
---

# A PDF holds only the images its pages show

An image in a box across several pages was written on each of them, also where only the empty part of the box shows. With `pageRanges`, the file could hold an image that none of its pages shows. The image is now written on the pages where it shows.

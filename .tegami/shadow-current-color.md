---
packages:
  takumi-core: patch
---

# A `box-shadow` without a colour is drawn

`box-shadow: 8px 8px 0` drew nothing. It now uses the element's text colour, as browsers do. Write `transparent` to keep such a shadow hidden.

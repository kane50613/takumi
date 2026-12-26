---
packages:
  takumi-core: minor
---

# Tables follow their HTML attributes

`cellspacing`, `cellpadding`, `border`, `bgcolor`, `align`, `valign`, `width`, and `height` on tables, rows, and cells now style them as in Chromium, and CSS still wins. HTML emails built with these attributes lay out as they do in a mail client. `text-align` also takes `-webkit-left`, `-webkit-center`, and `-webkit-right`, which place block children too.

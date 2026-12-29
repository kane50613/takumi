---
packages:
  takumi-core: patch
  takumi: patch
---

# Size the list of inline items from the box contents

Layout reserves room for the block’s text, marker and child boxes as it starts collecting inline items. Short table cells can keep their text for layout with less unused space.

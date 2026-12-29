---
packages:
  takumi-core: minor
  takumi-pdf: patch
---

# Use document order to find a heading or a list marker

Tagged PDFs resolve a heading and its descendants to one outline entry. List markers find their list item along the same ancestor chain. Existing destination IDs keep their byte encoding.

In `takumi-core`, `root.box_path(node.order)` visits the boxes from the root through the named descendant without allocating a list of child indices.

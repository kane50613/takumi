---
packages:
  "@takumi-rs/helpers": minor
---

# Table cells in JSX center vertically, as in a browser

A cell inside `<thead>`, `<tbody>`, or `<tfoot>` now centers its content when another cell makes the row taller. HTML strings already did this. In JSX, such cells lined up on their first line of text, near the top of the row. Set `verticalAlign: "baseline"` on the cells to keep that.

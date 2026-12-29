---
packages:
  takumi-pdf: minor
  takumi-core: minor
  "@takumi-rs/core": minor
---

# Read the page count and element positions of a PDF

`onLayout` runs once after a render with `pageCount` and `rects`. Every element with an `id` has a rectangle for each fragment, in points from the top left corner. Elements in a `header` or `footer` and `position: fixed` boxes, which repeat on every page, have none. In Rust, `render_document` returns the bytes, `page_count` and `rects` together.

```ts
// Before
const pdf = await render(invoice);

// After
const pdf = await render(invoice, {
  onLayout({ pageCount, rects }) {
    const total = rects.find((rect) => rect.id === "total");
    console.log(pageCount, total?.page);
  },
});
```

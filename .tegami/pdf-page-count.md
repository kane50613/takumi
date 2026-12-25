---
packages:
  takumi-pdf: minor
  "@takumi-rs/core": minor
---

# onLayout reports how many pages a PDF has

`render` in `takumi-pdf` takes an `onLayout` callback, so you no longer need to parse the PDF to count its pages. With `pageRanges`, it counts only the pages you keep.

```ts
const pdf = await render(html, {
  onLayout: ({ pageCount }) => console.log(`${pageCount} pages`),
});
```

In the `takumi-pdf` crate, `render_document` returns the bytes with their `page_count`.

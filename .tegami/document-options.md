---
packages:
  takumi-pdf: minor
  takumi-paint: minor
---

# Use the same JSX and font options for PDF and paint

Pass a promise for your font list directly to `fonts`. The `jsx` option also applies to PDF headers, footers, and page overrides. Both packages accept `signal`, `graphemeImages`, and `loadFallbacks` when reading a document.

```ts
// Before
await render(invoice, { fonts: await fonts });

// After
const options = { fonts, jsx: { tailwindClassesProperty: "classes" } };
await render(invoice, options);
await paint(invoice, options);
```

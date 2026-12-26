---
packages:
  takumi-pdf: patch
  takumi-paint: patch
---

# An option with a wrong name is reported

`takumi-pdf` and `takumi-paint` now print a warning for an option they do not have, and suggest one whose name is close. The option is still ignored.

```ts
await render(html, { heder: "Draft" });

// Before
// Nothing was printed, and the PDF had no header.

// After
// takumi: ignored the option `heder`, since `render` has no option of that name. Did you mean `header`?
```

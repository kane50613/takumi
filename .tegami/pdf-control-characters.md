---
packages:
  takumi-pdf: patch
---

# Pasted control characters no longer stop a PDF

Text copied from a word processor can hold U+000B, its line break inside a paragraph, and other control characters nobody sees. The PDF shows the font's empty box there, as an image does. PDF/A, PDF/UA and `uncoveredText: "blank"` leave a gap instead.

```ts
const pdf = await render("<p>line\u000Bbreak</p>");
// Before: throws `No font the text can use draws (U+000B)`
// After: a PDF, and the copied text has a space there
```

With `uncoveredText: "placeholder"`, the box of a missing character now copies as that character.

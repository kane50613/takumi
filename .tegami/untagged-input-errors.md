---
packages:
  takumi-core: patch
---

# Name the expected shape when an image source or `css` entry has the wrong type

An image `src` or a `css` entry of the wrong type, such as a number, now reports the shape it expected, for example ``invalid type: integer `5`, expected a URL, image bytes, or raw RGBA pixels``, instead of `data did not match any variant of untagged enum`.

```text
// Input: { src: 5 }
// Before: data did not match any variant of untagged enum ImageSourceInput
// After: invalid type: integer `5`, expected a URL, image bytes, or raw RGBA pixels

// Input: { css: [5] }
// Before: data did not match any variant of untagged enum CssSource
// After: invalid type: integer `5`, expected stylesheet text or a rule object
```

A rule object still accepts and rejects the same keys, `null` included.

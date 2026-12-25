---
packages:
  takumi-js: minor
---

# Find the largest font size that fits

`fitFontSize` returns the largest font size at which a title stays within a number of lines, a width, and a height. Before, you had to search with `measure()` yourself.

```tsx
import { fitFontSize } from "takumi-js";

const title = (fontSize: number) => <h1 style={{ fontSize }}>{post.title}</h1>;
const fontSize = await fitFontSize(title, { width: 720, min: 48, max: 108, maxLines: 2 });
```

It returns `null` when even `min` does not fit.

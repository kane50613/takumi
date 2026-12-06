---
packages:
  takumi-core: minor
---

# `tab-size` takes a length

`tab-size` accepts a non-negative length such as `40px`, `2em`, or `calc(20px + 1em)`, and tab stops sit that distance apart, as in Chrome. A length used to make the declaration invalid, so tabs fell back to 8 spaces. A number above 512 is no longer capped at 512 spaces.

```html
<pre style="tab-size: 2em">&#9;X</pre>
```

---
packages:
  takumi-core: patch
---

# Read `aspect-ratio: auto <ratio>`

takumi dropped `aspect-ratio: auto 16 / 9` as invalid. It now reads it as browsers do: replaced content keeps its natural ratio, anything else takes the ratio, and the ratio sizes the content box even under `box-sizing: border-box`.

```css
img {
  aspect-ratio: auto 4 / 3;
} /* 4 / 3 until the image has a size of its own */
```

An animated `aspect-ratio` now moves by the logarithm of the ratio, as CSS defines, so it is halfway at `2` between `1` and `4`.

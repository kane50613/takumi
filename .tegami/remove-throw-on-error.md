---
packages:
  takumi-js: major
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# An image that fails to fetch is left out, and `images.throwOnError` is removed

A render leaves out an image that fails to fetch and draws the rest, with a warning that names the URL, as it already did for an image that cannot be decoded. Chromium, satori, resvg, and WeasyPrint draw a page around a broken image the same way. An image whose URL `allowUrl` refuses still rejects the render, as satori rejects one.

#### Migration

```diff
- await render(<Card />, { images: { throwOnError: false } });
+ await render(<Card />);
```

A render that relied on the rejection now resolves without the image. Check the URLs it needs before rendering, or limit them with `allowUrl`.

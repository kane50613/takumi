---
packages:
  "@takumi-rs/core": major
  "@takumi-rs/wasm": major
  takumi-pdf: major
  takumi-paint: major
---

# A render fetches what it draws, and `prepare` is removed

A renderer's `render`, `renderSvg`, `measure`, `renderAnimation`, and `renderAsDataUrl` now do what `prepare` did before drawing. Each styles the source, fetches the images and `@font-face` files it draws, loads the `unicodeRange` subsets its text uses, and calls `loadFallbacks`. `render` and `measure` in `takumi-pdf` and `paint` in `takumi-paint` do the same. `images` takes the fetch limits `prepare` took: `fetch`, `timeout`, `maxBytes`, and `allowUrl`.

`prepare`, `prepareAnimation`, the `Prepared` class, and their option types `PrepareOptions`, `PreparedRenderOptions`, `PrepareAnimationOptions`, `PreparedSource`, `PreparedAnimation`, and `PrepareImagesInput` are removed. `ImagesInput` is now `RenderImagesInput`.

Every render now reports the characters no font draws, the families no font provides, and the images that failed to load. Before, a render without `prepare` reported them only when it passed `loadFallbacks`.

The renderer keeps the fonts a render loads while its [cache](https://takumi.kane.tw/docs/caching) has room, so a later render loads a font again only once the cache dropped it. A later render fetches its images again unless the [download store](https://takumi.kane.tw/docs/caching#downloaded-bytes) holds them.

#### Migration

```diff
- const prepared = await renderer.prepare(html, { width: 1200, height: 630, images: { timeout: 5000 } });
- const png = await renderer.render(prepared, { format: "png" });
+ const png = await renderer.render(html, {
+   width: 1200,
+   height: 630,
+   format: "png",
+   images: { timeout: 5000 },
+ });
```

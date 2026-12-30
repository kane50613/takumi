---
packages:
  takumi-js: patch
  "@takumi-rs/helpers": patch
---

# A cancelled `ImageResponse` stops its render

When the client leaves before the image is ready, `ImageResponse` now aborts the downloads and the render. It used to finish the image, then print "Failed to render image" or call `onError`. `ready` still rejects.

```tsx
const response = new ImageResponse(<Card />, { onError: report });

await response.body?.cancel();
// Before: the render goes on, then `report` is called
// After: the render stops, and `report` is not called
```

Images that differ only in the part after `#`, such as `icons.svg#home` and `icons.svg#search`, are now downloaded once per render. A `fetch` of your own still gets each URL as you wrote it.
